"""Run the provider's remote commands in local repositories through an SSH stub.

One must-fail control per verb that has one: create, cat, put, append, stop,
close, and list, which reads the inventory every verb reads first.
"""
import json
import base64
from concurrent.futures import ProcessPoolExecutor, as_completed
from contextlib import ExitStack, contextmanager, redirect_stderr, redirect_stdout
import errno
import fcntl
import hashlib
import io
import multiprocessing
import os
from pathlib import Path
import pty
import re
import runpy
import select
import shutil
import shlex
import signal
import subprocess
import sys
import tempfile
import tarfile
import time
from time import monotonic
from types import SimpleNamespace
import unittest
from unittest import mock

PACKAGE = Path(__file__).resolve().parents[2]
WORKER_TOKEN = "worker-token-fixture"
CODEX_AUTH = b'{"tokens":{"access_token":"fixture-codex"}}\n'
PI_AUTH = (b'{"openai-codex":{"type":"oauth","access":"fixture-pi","refresh":"refresh","expires":0},'
           b'"amazon-bedrock":{"type":"api_key","env":{"AWS_PROFILE":"fixture"}}}\n')


class WorkerNetworkTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.entry = runpy.run_path(str(PACKAGE / "scripts/lane-host-worker"))

    def test_bootstrap_fetch_has_its_own_timeout(self):
        repo = "owner/service"
        grant = self.entry["FleetGrant"](SimpleNamespace(
            fleet_export=Path("/fixture") / repo, fleet_publisher_uid=0,
            github_kit=Path("/fixture/kit"), uid=1), repo)
        environment = {"ORCH_LANE_GH_DISPATCHER": "gh", "ORCH_LANE_GIT_DISPATCHER": "git"}
        probe = json.dumps({"status": "ok", "repositories": [repo], "total_count": 1}).encode()
        scratch = Path.cwd() / "tmp"
        scratch.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            for bootstrap, elapsed, refused in [(True, 600, None), (False, 31, "short-failed"),
                                                (True, 601, "bootstrap-fetch-failed")]:
                with self.subTest(bootstrap=bootstrap, elapsed=elapsed):
                    def launch(words, **kwargs):
                        child = mock.MagicMock(pid=123, returncode=0)
                        child.__enter__.return_value = child
                        self.assertTrue(kwargs["start_new_session"])

                        def communicate(*, timeout):
                            if words[0] == "gh":
                                self.assertEqual(timeout, 30)
                                return probe, b""
                            if not bootstrap:
                                self.assertEqual(timeout, 30)
                            if elapsed > timeout:
                                raise subprocess.TimeoutExpired(words, timeout)
                            return b"", b""

                        child.communicate.side_effect = communicate
                        return child

                    with mock.patch.object(grant, "environment", return_value=environment), \
                            mock.patch.object(subprocess, "Popen", side_effect=launch), \
                            mock.patch.object(os, "killpg") as kill:
                        operation = (lambda: grant.bootstrap(directory, None, directory)) if bootstrap else (
                            lambda: self.entry["run"]("git", ["init"], directory, None, "short-failed"))
                        if refused is None:
                            operation()
                            kill.assert_not_called()
                        else:
                            with self.assertRaises(self.entry["Refusal"]) as error:
                                operation()
                            self.assertEqual((error.exception.key, error.exception.cause),
                                             (refused, "TimeoutExpired"))
                            kill.assert_called_once_with(123, signal.SIGKILL)

    def test_failed_unit_admits_retry_only_after_its_old_work_is_gone(self):
        idle_unit = self.entry["idle_unit"]
        idle = {"Id": "test.service", "ActiveState": "failed", "SubState": "failed",
                "InvocationID": "a" * 32, "MainPID": "0", "ControlPID": "0",
                "ControlGroup": "/test.service", "Job": "", "Restart": "no", "Type": "exec"}
        scratch = Path.cwd() / "tmp"
        scratch.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            root = Path(directory)
            group = root / "test.service"
            group.mkdir()
            events, plan = group / "cgroup.events", root / "launch.env"
            for changed, populated, old_plan, refused in [
                ({}, "populated 0\n", False, None),
                ({"ActiveState": "inactive"}, "populated 0\n", False, None),
                ({"ControlGroup": ""}, None, False, None),
                ({"ControlGroup": "/pruned.service"}, None, False, None),
                ({"ActiveState": "active"}, "populated 0\n", False, "unit-busy"),
                ({"MainPID": "17"}, "populated 0\n", False, "unit-busy"),
                ({"ControlPID": "18"}, "populated 0\n", False, "unit-busy"),
                ({"Job": "19"}, "populated 0\n", False, "unit-busy"),
                ({}, "populated 0\n", True, "unit-busy"),
                ({}, "populated 1\n", False, "unit-busy"),
                ({}, None, False, "unit-cgroup"),
                ({}, "frozen 0\n", False, "unit-cgroup"),
            ]:
                with self.subTest(changed=changed, populated=populated, old_plan=old_plan):
                    events.unlink(missing_ok=True)
                    plan.unlink(missing_ok=True)
                    if populated is not None:
                        events.write_text(populated)
                    if old_plan:
                        plan.symlink_to(root / "old-plan")
                    status = {**idle, **changed}
                    output = "".join(f"{key}={value}\n" for key, value in status.items()).encode("ascii")
                    with mock.patch.dict(idle_unit.__globals__, CGROUP_ROOT=root,
                                         startup_tool=mock.Mock(return_value=output)):
                        if refused is None:
                            self.assertEqual(idle_unit("test.service", plan)["InvocationID"], "a" * 32)
                        else:
                            with self.assertRaises(self.entry["Refusal"]) as error:
                                idle_unit("test.service", plan)
                            self.assertEqual(error.exception.cause, refused)

    def test_fleet_readiness_is_complete_and_from_the_claimed_invocation(self):
        invocation = "a" * 32
        peer = {"_SYSTEMD_UNIT": "test.service", "_SYSTEMD_INVOCATION_ID": invocation,
                "_PID": "12", "_UID": "0", "_TRANSPORT": "stdout"}
        fields = "policy=policy assignment=current image=image userns=14 netns=15 transport_pid=16"
        ready = {**peer, "MESSAGE": f"fleet: worker-network-ready {fields}"}
        probe = {**peer, "MESSAGE": f"fleet: worker-network-probe-ready {fields}"}

        def read(*rows, suffix=b"\n", qualifying=False):
            data = b"\n".join(json.dumps(row).encode() for row in rows) + suffix
            return self.entry["read_fleet_ready"](data, "test.service", invocation, 12, qualifying)

        self.assertEqual(read(ready)["transport_pid"], "16")
        self.assertIsNone(read(probe))
        self.assertEqual(read(probe, qualifying=True)["assignment"], "current")
        for rows, suffix in [
            ((ready,), b""),
            (({**ready, "_LINE_BREAK": "eof"},), b"\n"),
            (({**ready, "_SYSTEMD_INVOCATION_ID": "b" * 32},), b"\n"),
            (({**ready, "_PID": "17"},), b"\n"),
            (({**ready, "MESSAGE": ready["MESSAGE"].replace(" transport_pid=16", "")},), b"\n"),
            ((ready, ready), b"\n"),
        ]:
            with self.subTest(rows=rows, suffix=suffix):
                with self.assertRaises(self.entry["Refusal"]) as error:
                    read(*rows, suffix=suffix)
                self.assertEqual(error.exception.cause, "fleet-readiness")

    def test_a_stale_kendex_or_fleet_proof_refuses_release(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        launcher.probe = False
        launcher.binding = {"assignment": "current", "image": "image", "policy": "policy"}
        launcher.proof_path, launcher.enrollment_path = Path("proof"), Path("enrollment")
        launcher.policy_path, launcher.qualification_path = Path("policy"), Path("qualification")
        launcher.enrollment, launcher.policy = {"enrolled": True}, {"unit": "test.service"}
        ns_stat = [SimpleNamespace(st_dev=1, st_ino=14), SimpleNamespace(st_dev=1, st_ino=15)]
        identities = {"userns": {"dev": 1, "ino": 14}, "netns": {"dev": 1, "ino": 15}}
        paths = [mock.Mock(**{"stat.return_value": entry}) for entry in ns_stat]
        kendex = {"protocol": "worker-view-proof-v1", **launcher.binding, **identities,
                  "mounts": True, "sockets": True, "descriptors": True, "environment": True}
        fleet = {"policy": "policy", "image": "image", "systemd_independent": True,
                 "forbidden_paths": True, "encrypted_dns": True, "github_tls": True, "model_tls": True}
        records = {launcher.enrollment_path: launcher.enrollment, launcher.proof_path: kendex,
                   launcher.policy_path: launcher.policy, launcher.qualification_path: fleet}
        ready = {"policy": "policy"}
        with mock.patch.dict(launcher.recheck_proofs.__globals__, network_json=records.__getitem__):
            launcher.recheck_proofs(paths, identities, ready)
            for path, changed, cause in [
                (launcher.proof_path, {**kendex, "netns": {"dev": 1, "ino": 16}}, "proof-changed"),
                (launcher.qualification_path, {**fleet, "policy": "stale"}, "fleet-qualification"),
                (launcher.qualification_path, {**fleet, "encrypted_dns": 1}, "fleet-qualification"),
                (launcher.qualification_path, {}, "fleet-qualification"),
            ]:
                with self.subTest(path=path, cause=cause), mock.patch.dict(records, {path: changed}):
                    with self.assertRaises(self.entry["Refusal"]) as error:
                        launcher.recheck_proofs(paths, identities, ready)
                    self.assertEqual(error.exception.cause, cause)

    @unittest.skipUnless(hasattr(os, "pidfd_open"), "Linux process handles required")
    def test_dead_transport_and_replaced_unit_cannot_authorize_release(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        launcher.unit, launcher.probe, launcher.plan = "test.service", False, mock.Mock()
        launcher.binding = {"assignment": "current", "image": "image", "policy": "policy"}
        launcher.host_net = {"dev": 1, "ino": 13}
        identities = {"userns": {"dev": 1, "ino": 14}, "netns": {"dev": 1, "ino": 15}}
        invocation = "a" * 32
        status = {"InvocationID": invocation, "ControlGroup": "/test.service",
                  "ActiveState": "active", "MainPID": str(os.getpid())}
        with ExitStack() as fixture:
            worker_fd, held = os.pipe()
            fixture.callback(os.close, worker_fd)
            fixture.callback(os.close, held)
            for case in ("live", "dead", "replaced"):
                with self.subTest(case=case), ExitStack() as attempt:
                    child = attempt.enter_context(
                        subprocess.Popen([sys.executable, "-c", "import sys; sys.stdin.read()"],
                                         stdin=subprocess.PIPE)
                    )
                    if case == "dead":
                        child.stdin.close()
                        # Observe exit while retaining ownership of the child PID.
                        dead_fd = os.pidfd_open(child.pid)
                        attempt.callback(os.close, dead_fd)
                        readable, _, _ = select.select([dead_fd], [], [], 4)
                        self.assertTrue(readable, "transport fixture did not exit")
                    ready = {"policy": "policy", "assignment": "current", "image": "image",
                             "userns": "14", "netns": "15", "transport_pid": str(child.pid)}
                    last = {**status, "InvocationID": "b" * 32} if case == "replaced" else status
                    fake = {
                        "unit_status": mock.Mock(side_effect=[status, status, last]),
                        "cgroup": lambda pid: "0::/worker" if pid == "self" else "0::/test.service",
                        "system_tool": mock.Mock(return_value=b""),
                        "read_fleet_ready": mock.Mock(return_value=ready),
                        "verify_transport": mock.Mock(),
                    }
                    with mock.patch.dict(launcher.wait_ready.__globals__, fake):
                        deadline = time.monotonic_ns() + 4_000_000_000
                        if case == "live":
                            accepted, processes = launcher.wait_ready("", worker_fd, held, identities, deadline, attempt)
                            self.assertEqual(accepted, ready)
                            self.assertEqual(len(processes), 2)
                        else:
                            with self.assertRaises(self.entry["Refusal"]) as error:
                                launcher.wait_ready("", worker_fd, held, identities, deadline, attempt)
                            expected = "transport-exited" if case == "dead" else "transport-replaced"
                            self.assertEqual(error.exception.cause, expected)

    @unittest.skipUnless(hasattr(os, "pidfd_open"), "Linux process handles required")
    def test_cleanup_observes_launcher_death_while_the_wake_pipe_remains_open(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        launcher.unit = "test.service"
        scratch = Path.cwd() / "tmp"
        scratch.mkdir(exist_ok=True)
        with ExitStack() as fixture:
            root = Path(fixture.enter_context(tempfile.TemporaryDirectory(dir=scratch)))
            launcher.plan = root / "launch.env"
            launcher.plan.touch()
            namespace = root / "generation"
            namespace.mkdir()
            paths = [namespace / "user", namespace / "net"]
            stopped = root / "stopped"
            lease = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
            fixture.callback(os.close, lease)
            read, held = os.pipe()
            fixture.callback(os.close, read)
            fixture.callback(os.close, held)
            armed_read, armed_write = os.pipe()
            owner = fixture.enter_context(
                subprocess.Popen([sys.executable, "-c", "import sys; sys.stdin.read()"],
                                 stdin=subprocess.PIPE)
            )
            owner_fd = os.pidfd_open(owner.pid)
            fixture.callback(os.close, owner_fd)

            def unit_command(program, verb, *arguments, timeout):
                if (program, verb, arguments) != ("/usr/bin/systemctl", "stop", ("--system", "--", launcher.unit)):
                    raise AssertionError("watchdog did not stop its owned unit")
                if launcher.plan.exists():
                    raise AssertionError("the launch plan still authorizes a new start")
                stopped.touch()

            with mock.patch.dict(launcher.watch_cleanup.__globals__, system_tool=unit_command):
                watcher = os.fork()
                if watcher == 0:
                    launcher.watch_cleanup(read, owner_fd, lease, paths, armed_write)
                os.close(armed_write)
                try:
                    waiter = os.pidfd_open(watcher)
                    fixture.callback(os.close, waiter)
                    self.assertTrue(select.select([armed_read], [], [], 4)[0])
                    self.assertEqual(os.read(armed_read, 1), b"1")
                    owner.kill()
                    owner.wait(timeout=4)
                    readable, _, _ = select.select([waiter], [], [], 4)
                    self.assertTrue(readable, "watchdog did not finish after the launcher exited")
                    self.assertTrue(stopped.is_file())
                    self.assertFalse(namespace.exists())
                finally:
                    os.close(armed_read)
                    # The watchdog remains this test's child even after exit.
                    os.kill(watcher, signal.SIGKILL)
                    os.waitpid(watcher, 0)

    def test_namespace_names_are_revoked_when_unit_stop_fails(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        launcher.unit = "test.service"
        scratch = Path.cwd() / "tmp"
        scratch.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            root = Path(directory)
            launcher.plan = root / "plan.env"
            launcher.plan.touch()
            generation = root / "generation"
            generation.mkdir()
            paths = [generation / "user", generation / "net"]
            for path in paths:
                path.touch()
            detached = mock.Mock()
            failed_stop = mock.Mock(side_effect=self.entry["Refusal"]("systemctl-failed"))
            with mock.patch.dict(launcher.revoke_route.__globals__,
                                 system_tool=failed_stop, kernel_call=detached):
                self.assertEqual(launcher.revoke_route(paths), 2)
            self.assertFalse(launcher.plan.exists())
            self.assertFalse(generation.exists())
            detached.assert_has_calls([mock.call("umount2", os.fsencode(path), 2) for path in paths])
            failed_stop.assert_called_once()

    @unittest.skipUnless(hasattr(os, "pidfd_open"), "Linux process handles required")
    def test_early_worker_refusal_keeps_its_key_and_its_own_stderr_line(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        reader, writer = os.pipe()
        shared_read, shared_write = os.pipe()
        ack_read, ack_write = os.pipe()
        # A stand-in for a refusing gate: its frame, then its diagnostic in
        # two writes to the stderr it shares with the launcher, then exit.
        # Its line stays open until the launcher waits on the worker child,
        # so a launcher that reports without that wait writes into it on
        # every run.
        child = os.fork()
        if child == 0:
            try:
                os.close(reader)
                os.close(shared_read)
                os.close(ack_write)
                os.write(writer, b'{"protocol":"worker-view-refusal-v1",'
                                 b'"refusal":{"key":"checkout-missing","cause":null}}\n')
                os.write(shared_write, b"agent-runtime: checkout-missing")
                os.read(ack_read, 1)
                os.write(shared_write, b"\n")
            finally:
                os._exit(1)
        os.close(writer)
        os.close(ack_read)
        child_fd = os.pidfd_open(child)
        real_poll = launcher.gate_proof.__globals__["process_poll"]

        def poll(*fds, timeout=None):
            if child_fd in fds and (timeout is None or timeout > 0):
                os.write(ack_write, b"x")
            return real_poll(*fds, timeout=timeout)

        try:
            with mock.patch.dict(launcher.gate_proof.__globals__, process_poll=poll), \
                    self.assertRaises(self.entry["Refusal"]) as error:
                launcher.gate_proof(reader, child_fd, {}, time.monotonic_ns() + 4_000_000_000)
            # main's report: one keyed line once gate_proof hands back the refusal.
            os.write(shared_write, f"lane-host-worker: {error.exception}\n".encode())
        finally:
            os.close(ack_write)
            os.close(child_fd)
            os.close(reader)
            os.close(shared_write)
            os.waitpid(child, 0)
        with os.fdopen(shared_read, "rb") as shared:
            lines = shared.read().splitlines()
        self.assertEqual(lines, [b"agent-runtime: checkout-missing", b"lane-host-worker: checkout-missing"])

    @unittest.skipUnless(hasattr(os, "pidfd_open"), "Linux process handles required")
    def test_only_a_frameless_usage_exit_names_a_gate_contract_mismatch(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        oversized = b"{" + b" " * self.entry["STARTUP_REPLY_LIMIT"] + b"}\n"
        # A stand-in for the worker child: it writes FRAME to the proof pipe,
        # then exits with a status or dies by a signal.
        for frame, ending, number, cause in [
            (b"", "exit", 2, "gate-contract"),
            (b"", "exit", 1, "view-unconfirmed"),
            (b"", "exit", 0, "view-unconfirmed"),
            (b"", "signal", signal.SIGINT, "view-unconfirmed"),
            (b"not a frame\n", "exit", 2, "view-unconfirmed"),
            (oversized, "exit", 2, "view-unconfirmed"),
            (b'{"protocol":"worker-view-refusal-v1","refusal":'
             b'{"key":"worker-network-unavailable","cause":"gate-contract"}}\n', "exit", 1, "gate-contract"),
        ]:
            with self.subTest(frame=frame[:32], ending=ending, number=number):
                reader, writer = os.pipe()
                child = os.fork()
                if child == 0:
                    try:
                        os.close(reader)
                        os.write(writer, frame)
                        os.close(writer)
                        if ending == "signal":
                            signal.signal(number, signal.SIG_DFL)
                            os.kill(os.getpid(), number)
                    finally:
                        os._exit(number if ending == "exit" else 70)
                os.close(writer)
                child_fd = os.pidfd_open(child)
                try:
                    with self.assertRaises(self.entry["Refusal"]) as error:
                        launcher.gate_proof(reader, child_fd, {}, time.monotonic_ns() + 4_000_000_000)
                finally:
                    os.close(child_fd)
                    os.close(reader)
                    _, status = os.waitpid(child, 0)
                self.assertEqual(status, number << 8 if ending == "exit" else number)
                self.assertEqual((error.exception.key, error.exception.cause),
                                 ("worker-network-unavailable", cause))

    def test_worker_seat_reports_runtime_usage_without_retrying(self):
        scratch = Path.cwd() / "tmp"
        scratch.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            root = Path(directory)
            runtime = root / "agent-runtime"
            runtime.write_text("""#!/bin/sh
printf '%s\\n' "$9" >> calls
printf '%s\\n' 'fixture-runtime-stderr' >&2
exit 2
""")
            runtime.chmod(0o700)
            assignment_type = self.entry["Assignment"]
            assignment = assignment_type.__new__(assignment_type)
            assignment.root, assignment.root_fd, assignment.runtime = root, None, runtime
            assignment.seat = SimpleNamespace(harness="claude", access_only=True)
            with self.assertRaises(self.entry["Refusal"]) as error:
                assignment.copy_sign_in(root / "seat", root / "stage")
            self.assertEqual(error.exception.reply(),
                             {"key": "worker-seat-unconfirmed", "cause": "runtime-usage"})
            self.assertEqual((root / "calls").read_text().splitlines(), ["--access-only"])

    def test_a_claude_registration_lasts_while_its_assignment_may_launch_on_the_staged_token(self):
        class Staging(Exception):
            pass

        def failed_launch(assignment, _phase):
            with assignment.seat.admission(assignment.registration, assignment.process):
                raise Staging

        def close(assignment, phase):
            assignment.close(phase)

        def stop(assignment, phase):
            assignment.stop(phase)

        # name, registered before, phase, operation, raised, registered after, process record after
        rows = [
            ("a first staging fails", False, "prepared", failed_launch, Staging, False, True),
            ("a relaunch's staging fails", True, "prepared", failed_launch, Staging, True, True),
            ("stop confirms the group gone", True, "prepared", stop, None, False, True),
            ("stop resumed after it recorded stopped", True, "stopped", stop, None, False, True),
            ("close", True, "prepared", close, None, False, False),
        ]
        scratch = Path.cwd() / "tmp"
        scratch.mkdir(exist_ok=True)
        for name, registered, phase, operation, raised, kept, process_kept in rows:
            with self.subTest(name), tempfile.TemporaryDirectory(dir=scratch) as directory:
                base = Path(directory)
                seat_dir, root = base / "provider/claude/seat", base / "root"
                seat_dir.mkdir(parents=True)
                root.mkdir()
                args = SimpleNamespace(seat_dir=seat_dir, seat_harness="claude", uid=os.getuid(), root=root)
                seat = self.entry["WorkerSeat"](args, "provider")
                entry = seat_dir.stat()
                seat.identity = (entry.st_dev, entry.st_ino)
                assignment_type = self.entry["Assignment"]
                assignment = assignment_type.__new__(assignment_type)
                assignment.root, assignment.root_fd = root, os.open(root, os.O_RDONLY | os.O_DIRECTORY)
                self.addCleanup(os.close, assignment.root_fd)
                assignment.seat, assignment.fleet, assignment.uid = seat, None, os.getuid()
                assignment.binding = {"item": "test-1"}
                assignment.record = root / "test-1.json"
                assignment.registration = "test-1.g1"
                assignment.process = root / "test-1.g1.process"
                assignment.checkout = root / "test-1.g1.checkout"
                assignment.seat_view = root / "test-1.g1.seat"
                assignment.seat_stage = root / "test-1.g1.seat-stage"
                assignment.settings_view = root / "test-1.g1.settings"
                assignment.process_result = mock.Mock(return_value={"stop": {"outcome": "already-gone"}})
                assignment.write_phase(phase)
                assignment.process.write_text("{}")
                registration = seat_dir / ".fenced-assignments" / assignment.registration
                if registered:
                    with seat.admission(assignment.registration, assignment.process):
                        pass
                if raised is None:
                    operation(assignment, phase)
                else:
                    with self.assertRaises(raised):
                        operation(assignment, phase)
                self.assertEqual((registration.exists(), assignment.process.exists()), (kept, process_kept))

    def test_a_claude_relaunch_retires_the_old_group_record_before_renewal_can_read_it(self):
        class Staging(Exception):
            pass

        scratch = Path.cwd() / "tmp"
        scratch.mkdir(exist_ok=True)
        for group, stage_fails, refusal in (
            ({"reading": "gone"}, False, None),
            ({"reading": "gone"}, True, None),
            ({"reading": "live"}, False, {"key": "group-live", "cause": None}),
            ({"reading": "unreadable", "cause": "stat-unread"}, False,
             {"key": "group-unread", "cause": "stat-unread"}),
        ):
            with self.subTest(group=group, stage_fails=stage_fails), ExitStack() as stack:
                base = Path(stack.enter_context(tempfile.TemporaryDirectory(dir=scratch)))
                seat_dir, root = base / "provider/claude/seat", base / "root"
                seat_dir.mkdir(parents=True)
                root.mkdir()
                args = SimpleNamespace(seat_dir=seat_dir, seat_harness="claude", uid=os.getuid(), root=root)
                seat = self.entry["WorkerSeat"](args, "provider")
                seat.check = mock.Mock()
                assignment_type = self.entry["Assignment"]
                assignment = assignment_type.__new__(assignment_type)
                assignment.root, assignment.root_fd = root, os.open(root, os.O_RDONLY | os.O_DIRECTORY)
                stack.callback(os.close, assignment.root_fd)
                assignment.seat, assignment.uid = seat, os.getuid()
                assignment.registration = "test-1.g1"
                assignment.process = root / "test-1.g1.process"
                assignment.seat_view = root / "test-1.g1.seat"
                assignment.seat_stage = root / "test-1.g1.seat-stage"
                assignment.settings_view = root / "test-1.g1.settings"
                assignment.seat_view.mkdir()
                old_record = "previous group record"
                assignment.process.write_text(old_record)
                with seat.admission(assignment.registration, assignment.process):
                    pass
                registration = seat_dir / ".fenced-assignments" / assignment.registration
                credentials_lock = seat_dir / ".lanes-refresh.lock"
                admit = seat.admission

                @contextmanager
                def read_at_unlock(name, process):
                    with admit(name, process):
                        yield
                    with credentials_lock.open("rb") as lock:
                        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        recorded = Path(json.loads(registration.read_text())["process"])
                        self.assertEqual(recorded, assignment.process)
                        self.assertFalse(recorded.exists())

                seat.admission = read_at_unlock

                def check_locked():
                    with credentials_lock.open("rb") as lock:
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    self.assertEqual(assignment.process.read_text(), old_record)

                def read_group(_verb):
                    check_locked()
                    return group

                def stage(_source, target):
                    check_locked()
                    if stage_fails:
                        raise Staging
                    (target / "sign-in").touch()

                assignment.process_result = mock.Mock(side_effect=read_group)
                assignment.copy_sign_in = mock.Mock(side_effect=stage)
                if refusal is not None:
                    with self.assertRaises(self.entry["Refusal"]) as error:
                        assignment.seat_mounts()
                    self.assertEqual(error.exception.reply(), refusal)
                    assignment.copy_sign_in.assert_not_called()
                elif stage_fails:
                    with self.assertRaises(Staging):
                        assignment.seat_mounts()
                else:
                    assignment.seat_mounts()
                assignment.process_result.assert_called_once_with("group")
                self.assertEqual(json.loads(registration.read_text())["process"], str(assignment.process))
                if refusal is not None or stage_fails:
                    self.assertEqual(assignment.process.read_text(), old_record)

    def test_final_gate_frame_distinguishes_a_refusal_from_successful_exec_eof(self):
        for frame in (b"", b'{"protocol":"worker-view-refusal-v1","refusal":{"key":"io-failed","cause":"errno-2"}}\n'):
            with self.subTest(frame=frame):
                reader, writer = os.pipe()
                with os.fdopen(reader, "rb") as read:
                    with os.fdopen(writer, "wb") as write:
                        write.write(frame)
                    if not frame:
                        self.assertIsNone(self.entry["worker_view_frame"](read.fileno(), allow_eof=True))
                    else:
                        with self.assertRaises(self.entry["Refusal"]) as error:
                            self.entry["worker_view_frame"](read.fileno(), allow_eof=True)
                        self.assertEqual((error.exception.key, error.exception.cause), ("io-failed", "errno-2"))

    def test_worker_handoff_reports_the_failing_operation_and_errno(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        launcher.binding = {"worker_uid": 11, "worker_gid": 12}
        call_error = OSError(errno.EPERM, "sensitive details")
        for failed, expected in [
            ("setns", "worker-setns"), ("port", "worker-port"), ("setgroups", "worker-setgroups"),
            ("setresgid", "worker-setresgid"), ("setresuid", "worker-setresuid"),
            ("prctl", "worker-parent-death"),
        ]:
            with self.subTest(failed=failed):
                def kernel_call(name, *_arguments):
                    if name == failed:
                        raise call_error

                child_os = SimpleNamespace(
                    **{name: mock.Mock(side_effect=call_error if name == failed else None)
                       for name in ("setgroups", "setresgid", "setresuid")},
                    write=mock.Mock(), _exit=mock.Mock(side_effect=SystemExit(1)),
                )
                launcher.open_worker_port = mock.Mock(side_effect=call_error if failed == "port" else None)
                with mock.patch.dict(launcher.start_worker.__globals__, os=child_os,
                                     close_other_fds=mock.Mock(), kernel_call=kernel_call):
                    with self.assertRaises(SystemExit):
                        launcher.start_worker(None, [], {"net_fd": 3, "proof_fd": 4}, {}, 5, 6)
                fd, wire = child_os.write.call_args.args
                self.assertEqual(fd, 4)
                self.assertEqual(json.loads(wire), {
                    "protocol": "worker-view-refusal-v1",
                    "refusal": {"key": "worker-network-unavailable", "cause": f"{expected}-errno-{errno.EPERM}"},
                })

    def test_probe_entry_refuses_paths_shadowed_by_the_worker_view(self):
        image_program = self.entry["WorkerNetwork"].image_program
        for folder in ("workspace", "dev", "proc", "run", "tmp"):
            with self.subTest(folder=folder), self.assertRaises(self.entry["Refusal"]) as error:
                image_program(Path("/unused-image"), f"/{folder}/probe")
            self.assertEqual(error.exception.cause, "gate-program")

    @unittest.skipUnless(hasattr(os, "pidfd_open"), "Linux process handles required")
    def test_failed_watchdog_initialization_refuses_and_revokes(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        launcher.watch_cleanup = lambda *_args: os._exit(4)
        launcher.revoke_route = mock.Mock(return_value=0)
        paths = [Path("unused-user-handle"), Path("unused-network-handle")]
        with open(os.devnull, "rb") as lease:
            with self.assertRaises(self.entry["Refusal"]) as error, ExitStack() as stack, ExitStack() as cleanup:
                launcher.arm_watchdog(lease.fileno(), paths, stack, cleanup)
            self.assertEqual(error.exception.cause, "cleanup-watchdog")
        launcher.revoke_route.assert_called_once_with(paths)

    @unittest.skipUnless(hasattr(os, "pidfd_open"), "Linux process handles required")
    def test_cleanup_failure_keeps_the_startup_refusal_and_its_own_cause(self):
        launcher = self.entry["WorkerNetwork"].__new__(self.entry["WorkerNetwork"])
        close_fds = self.entry["close_other_fds"]

        def failed_stop(wake_fd, _owner, _lease, _paths, armed_fd):
            close_fds({wake_fd, armed_fd})
            os.write(armed_fd, b"1")
            os.close(armed_fd)
            select.select([wake_fd], [], [], 4)
            os._exit(2)

        launcher.watch_cleanup = failed_stop
        paths = [Path("unused-user-handle"), Path("unused-network-handle")]
        refusal = self.entry["Refusal"]
        for startup in (None, refusal("checkout-untrusted", "private-owner"), refusal("checkout-failed", exit_code=9)):
            with self.subTest(startup=startup), open(os.devnull, "rb") as lease:
                with self.assertRaises(refusal) as error, ExitStack() as stack, ExitStack() as cleanup:
                    launcher.arm_watchdog(lease.fileno(), paths, stack, cleanup)
                    if startup is not None:
                        raise startup
                if startup is None:
                    self.assertEqual(error.exception.key, "worker-network-unavailable")
                    self.assertEqual(error.exception.cause, "unit-stop-unconfirmed")
                else:
                    self.assertEqual(error.exception.key, startup.key)
                    self.assertEqual(error.exception.cause, startup.cause)
                    self.assertEqual(error.exception.exit_code, startup.exit_code)
                    self.assertIn("cleanup=unit-stop-unconfirmed", str(error.exception))


class HostedLinearCredentialTests(unittest.TestCase):
    def test_hosted_route_strips_each_credential_the_linear_package_declares(self):
        """The linear package declares the Linear credentials it reads
        (`linear_credential_names`, its lib/common.sh). Create's projection of
        the controller's private file drops each one's line, and SSH is
        handed none of them from the controller's environment."""
        common = PACKAGE.parent / "linear/scripts/lib/common.sh"
        scratch = Path.cwd() / "tmp"
        scratch.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            env = {"PATH": os.environ["PATH"], "HOME": directory, "LINEAR_SKIP_API_KEY_RESOLUTION": "1"}
            # The package resolves its project from the git checkout it runs in.
            for args in (("init", "-q"), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false")):
                subprocess.run(["git", *args], cwd=directory, env=env, check=True, capture_output=True)
            declared = subprocess.run(
                ["bash", "-c", 'source "$1"\nprintf "%s\\n" "${linear_credential_names[@]}"', "linear-declaration",
                 str(common)], cwd=directory, env=env, capture_output=True)
        self.assertEqual(declared.returncode, 0, declared.stderr)
        names = declared.stdout.decode().split()
        # A read that lost the list: Fleet's worker token is one it declares.
        self.assertIn("LINEAR_WORKER_APP_TOKEN", names)
        provider = runpy.run_path(str(PACKAGE / "scripts/lane-host-ssh"))
        private = b"".join(f"{name}=controller-fixture\n".encode() for name in names) + b"KEEP=1\n"
        self.assertEqual(provider["project_hosted_settings"](private, "fixture.env", None), b"KEEP=1\n")
        with mock.patch.dict(os.environ, {name: "controller-fixture" for name in names}):
            handed = provider["ssh_environment"]()
        self.assertEqual(sorted(set(names) & set(handed)), [])


def item_record(state_dir, item="TEST-1"):
    """The item's state file under a state directory, as orch-runtime places it."""
    return Path(state_dir) / "items" / item / f"workflow-state-{item}.json"


def refusals(stderr, key):
    """The fields of each `lane-host-ssh: KEY` line before the `fix=` field
    that ends it. A line without that field has no entry, so a refusal the
    runtime would not record fails its caller's assertion."""
    prefix = b"lane-host-ssh: " + key.encode() + b" "
    return [line.partition(b" fix=")[0].split() for line in stderr.splitlines()
            if line.startswith(prefix) and b" fix=" in line]


def recorded_cause(stderr):
    """The line the runtime records as a failed call's cause, by the protocol
    it reads providers through (schemas/lane-host.md § Provider protocol): the
    last line carrying a fix= field, else the first non-blank line."""
    lines = [line.strip() for line in stderr.splitlines() if line.strip()]
    fixed = [line for line in lines if any(field.startswith(b"fix=") for field in line.split())]
    return fixed[-1] if fixed else (lines or [b"stderr=empty"])[0]


def plant_record(state_dir, text, item="TEST-1"):
    """Write the item's state file under a state directory, its folder made."""
    record = item_record(state_dir, item)
    record.parent.mkdir(parents=True, exist_ok=True)
    record.write_text(text)
    return record


class SshHostTests(unittest.TestCase):
    def _callSetUp(self):
        self._setup_started = monotonic()
        try:
            super()._callSetUp()
        finally:
            self._setup_finished = monotonic()

    def doCleanups(self):
        started = monotonic()
        try:
            return super().doCleanups()
        finally:
            if hasattr(self, "_setup_finished"):
                print(f"case-timing suite=lane-host-ssh case={self._testMethodName} "
                      f"setup={self._setup_finished - self._setup_started:.3f} "
                      f"test={started - self._setup_finished:.3f} cleanup={monotonic() - started:.3f}",
                      file=sys.stderr, flush=True)

    @classmethod
    def setUpClass(cls):
        cls._runtime_env = os.environ.copy()
        cls._transport_inputs = None
        cls._source_inputs = None
        cls._controller_inputs = None
        cls._tree_inputs = {}
        cls._file_inputs = {}

    def setUp(self):
        scratch = getattr(self, "control_scratch", Path.cwd() / "tmp")
        scratch.mkdir(exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=scratch)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self._source = self.root / "source"
        self._source_ready = False
        self._provider_support = set()
        self.bin = self.root / "bin"
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("LANE_HOST_", "SSH_TEST_", "WORKTREE_", "BOT_", "KENDEX_", "LINEAR_")) and k != "ORCH_ARCHIVE_ROOT"}
        self.env.update(REAL_GIT=shutil.which("git"), REAL_CHMOD=shutil.which("chmod"),
                        REAL_PYTHON=sys.executable, SSH_TEST_SOURCE=str(self._source),
                        SSH_TEST_LOG=str(self.root / "calls"), ORCH_ARCHIVE_ROOT=str(self.root / "fleet/archive"),
                        HOME=str(self.root),
                        PATH=str(self.bin) + os.pathsep + os.environ["PATH"])
        for name in ("CONFIG", "DATA", "STATE", "CACHE"):
            self.env[f"XDG_{name}_HOME"] = str(self.root / f"xdg-{name.lower()}")
        self.git_env = {key: self.env[key] for key in ("HOME", "PATH", "REAL_GIT")}
        self.account = self.root / "local account"
        self.script = self.root / "orch/scripts/lane-host-ssh"
        # The neutral fixture is captured before any test changes it. Only bytes
        # and metadata are shared; writable files and Git objects belong to cases.
        if type(self)._transport_inputs is None:
            self.prepare_transport()
            type(self)._transport_inputs = self.capture_inputs(self.root)
        else:
            self.install_inputs(self._transport_inputs, self.root)
        self.row = dict(repo="owner/repo", item="TEST-1", target="lane.example",
                        clone=str(self.root / "remote clone's"), account=str(self.root / "remote account's"))
        self.inventory = self.root / "inventory.json"
        self.inventory.write_text(json.dumps([self.row]))
        self.controller = self.root / "controller-source"
        self.controller.mkdir()
        (self.controller / ".env.local").symlink_to(self._source / ".env.local")
        self.publication = self.controller / "worker.env"
        self.publication.write_text(f"LINEAR_WORKER_APP_TOKEN={WORKER_TOKEN}\n")
        self.controller_settings = self.controller / "kendex.settings.toml"
        self.controller_settings.write_text('[env]\nKENDEX_ENV_FILE = "worker.env"\n')
        self.env.update(LANE_HOST_SSH_INVENTORY=str(self.inventory), LANE_HOST_SSH_SOURCE=str(self.controller))

    def prepare_transport(self):
        self.bin.mkdir()
        self.executable(self.bin / "ssh", '''#!/usr/bin/env bash
set -euo pipefail
printf '%s\\n' "$*" >> "$SSH_TEST_LOG"
# SSH_TEST_FAIL=N refuses every connection with N, as ssh does, after the
# refusal line SSH_TEST_FAIL_LINE names.
if [[ "${SSH_TEST_FAIL:-0}" != 0 ]]; then
  [[ -z "${SSH_TEST_FAIL_LINE:-}" ]] || printf '%s\n' "$SSH_TEST_FAIL_LINE" >&2
  exit "$SSH_TEST_FAIL"
fi
tty_off=false
target=
after_separator=false
for arg in "$@"; do
  if [[ "$after_separator" == true ]]; then target="$arg"; after_separator=false; fi
  if [[ "$arg" == -- ]]; then after_separator=true; fi
  if [[ "$arg" == -T ]]; then tty_off=true; fi
done
if [[ -n "${SSH_TEST_EXPECT_TARGET:-}" ]]; then
  if [[ "$target" != "$SSH_TEST_EXPECT_TARGET" ]]; then
    printf 'ssh-test: wrong-target=%s\\n' "$target" >&2
    exit 255
  fi
  printf 'ssh-test: transport diagnostic\\n' >&2
  umask 022
fi
if [[ -n "${SSH_TEST_CUT:-}" ]]; then
  head -c "$SSH_TEST_CUT" | bash -c "${!#}"
  exit
fi
if [[ "${SSH_TEST_REQUEST_TTY:-}" == force && "$tty_off" == false ]]; then
  bash -c "${!#}" | "$REAL_PYTHON" -c 'import sys; sys.stdout.buffer.write(sys.stdin.buffer.read().replace(b"\\n", b"\\r\\n"))'
  exit
fi
if [[ -n "${SSH_TEST_REMOTE_BIN:-}" ]]; then
  export PATH="$SSH_TEST_REMOTE_BIN:$PATH"
fi
if [[ -n "${SSH_TEST_REMOTE_KENDEX_ENV_FILE:-}" ]]; then
  export KENDEX_ENV_FILE="$SSH_TEST_REMOTE_KENDEX_ENV_FILE"
fi
exec bash -c "${!#}"
''')
        self.executable(self.bin / "git", '''#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" == clone ]]; then
  [[ "$3" != https://github.com/* ]] || exit 17
  exec "$REAL_GIT" clone -- "$SSH_TEST_SOURCE" "${!#}"
fi
exec "$REAL_GIT" "$@"
''')
        self.executable(self.bin / "chmod", '''#!/usr/bin/env bash
if [[ "${SSH_TEST_BSD_CHMOD:-0}" == 1 && "${2:-}" == -- ]]; then exit 97; fi
exec "$REAL_CHMOD" "$@"
''')
        self.executable(self.bin / "kendex", '''#!/usr/bin/env bash
printf 'kendex %s\\n' "$*" >> "$SSH_TEST_LOG"
if [[ "$1" == generated-paths ]]; then
  [[ "${SSH_TEST_GENERATED_PATHS_STATUS:-0}" == 0 ]] || exit "$SSH_TEST_GENERATED_PATHS_STATUS"
  printf '%s\\n' "${SSH_TEST_GENERATED_PATHS:-[]}"
  exit 0
fi
''')
        self.executable(self.bin / "gh", '''#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" == repo && "$2" == clone ]]; then
  printf 'gh %s\\n' "$*" >> "$SSH_TEST_LOG"
  [[ "$#" == 4 && "$3" == owner/repo && "${SSH_TEST_GIT_PROTOCOL:-ssh}" == ssh ]] || exit 9
  [[ "${SSH_TEST_CLONE_FAIL:-0}" == 0 ]] || exit "$SSH_TEST_CLONE_FAIL"
  exec "$REAL_GIT" clone -- "$SSH_TEST_SOURCE" "$4"
fi
if [[ "$1" == repo && "$2" == view ]]; then
  [[ "$4" == --json && "$5" == nameWithOwner && "$6" == --jq && "$7" == .nameWithOwner ]] || exit 9
  if [[ "$3" == "$SSH_TEST_SOURCE" ]]; then printf '%s\\n' "${SSH_TEST_REPO_NAME:-owner/repo}"; else printf 'other/repo\\n'; fi
fi
''')
        self.account.mkdir()
        (self.account / "setup-token").write_text("claude-secret-fixture")
        (self.account / "auth.json").write_bytes(CODEX_AUTH)
        self.copy_file(PACKAGE / "scripts/lane-host-ssh", self.script)

    @property
    def source(self):
        self.prepare_checkout()
        return self._source

    def prepare_checkout(self):
        if not self._source_ready:
            if type(self)._source_inputs is None:
                self.prepare_source(self._source)
                type(self)._source_inputs = self.capture_inputs(self._source)
            else:
                self.install_inputs(self._source_inputs, self._source)
            self._source_ready = True

    def prepare_controller(self):
        # Archive settings belong to this checkout even under the outer repo's tmp/.
        git_dir = self.root / ".git"
        if git_dir.exists():
            return
        if type(self)._controller_inputs is None:
            for args in (("init", "-q"), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false")):
                subprocess.run([self.env["REAL_GIT"], "-C", str(self.root), *args],
                               env=self.git_env, check=True, capture_output=True)
            type(self)._controller_inputs = self.capture_inputs(git_dir)
        else:
            self.install_inputs(self._controller_inputs, git_dir)

    def prepare_source(self, source):
        source.mkdir()
        # Every item's tree sits at the clone's one hosted path, as the real
        # command places it. Like the real command, exists answers for the
        # item the tree there was created for, recorded beside it, and a
        # reuse brings the tree to the base unless the row's tree holds work
        # of its own (SSH_TEST_TREE_KEEPS).
        wt = source / ".agents/skills/worktree/scripts/worktree"
        self.executable(wt, '''#!/usr/bin/env bash
set -euo pipefail
printf 'worktree %s\\n' "$*" >> "$SSH_TEST_LOG"
path="$PWD-worktree"
# The provider's option probe, `create ITEM --keep-published`, which the real
# parser refuses before any action for want of --keep-on-conflict, so ahead
# of any refusal a row plants below.
if [[ "$1" == create && " $* " == *" --keep-published "* && " $* " != *" --keep-on-conflict "* ]]; then
  printf 'worktree-keep-mode-required: --keep-published\\n  Error: refused\\n' >&2
  exit 1
fi
# SSH_TEST_WORKTREE_REFUSAL=VERB:KEY refuses VERB as the real command does:
# keyed lines of its own, none carrying fix=, a notice before the refusal.
if [[ "${SSH_TEST_WORKTREE_REFUSAL:-}" == "$1:"* ]]; then
  printf 'worktree-github-auth: fallback=none\\nworktree-%s: %s\\n  Error: refused\\n' "${SSH_TEST_WORKTREE_REFUSAL#*:}" "$PWD" >&2
  exit 1
fi
case "$1" in
create)
  if [[ -d "$path" ]]; then
    [[ " $* " == *" --reuse "* ]] || exit 75
    [[ -n "${SSH_TEST_TREE_KEEPS:-}" ]] || git -C "$path" checkout -q --detach "$(git rev-parse HEAD)"
  else
    [[ " $* " != *" --reuse "* ]] || exit 1
    git worktree add --detach "$path" >&2
    printf '%s\\n' "$2" > "$path.item"
  fi
  printf '%s\\n' "$path" ;;
exists)
  if [[ -d "$path" && ( ! -f "$path.item" || "$(cat -- "$path.item")" == "$2" ) ]]; then printf 'true\\n'
  else printf 'false\\n'; fi ;;
path) if [[ -d "$path" ]]; then printf '%s\\n' "$path"; else printf '%s\\n' "$PWD/configured-$2"; fi ;;
remove)
  if [[ -n "${SSH_TEST_CLOSE_STDOUT:-}" ]]; then
    printf 'before-delete:%s\\n' "$(cat -- "$SSH_TEST_CLOSE_STDOUT")" >> "$SSH_TEST_LOG"
  fi
  if [[ -d "$path" ]]; then git worktree remove --force "$path"; fi
  rm -f -- "$path.item"
  # SSH_TEST_WORKTREE_MAIL_KEPT=DIR answers as the real remove does when a
  # lane mailbox cannot join the main checkout's: the tree removed, the
  # mailbox kept at DIR, then the merged branch deleted, and exit 1.
  if [[ -n "${SSH_TEST_WORKTREE_MAIL_KEPT:-}" ]]; then
    . "${BASH_SOURCE[0]%/*}/lib/messages.sh"
    worktree_message lane-mail-kept "$SSH_TEST_WORKTREE_MAIL_KEPT" \\
      "Error: a lane mailbox could not join $PWD/tmp/lane-mail; its mail is kept at $SSH_TEST_WORKTREE_MAIL_KEPT" >&2
    worktree_message branch-deleted test-1 "Deleted branch 'test-1' — merged into origin/main." >&2
    exit 1
  fi ;;
esac
''')
        # create reads the clone's settings through the worktree command's own loader.
        (wt.parent / "lib").mkdir()
        for name in ("kendex-env.sh", "messages.sh", "links.sh"):
            self.copy_file(PACKAGE.parent / f"worktree/scripts/lib/{name}", wt.parent / "lib" / name)
        scripts = source / ".agents/skills/orch/scripts"
        scripts.mkdir(parents=True)
        for name in ("resolve-base-branch", "sync-base", "lane-marker"):
            self.copy_file(PACKAGE / "scripts" / name, scripts / name)
        # orch's setup on the host, the clone's binaries already built: its
        # two lines in the order it builds them, orch-runtime's last, the one
        # the create's record names.
        self.executable(scripts / "setup", '''#!/usr/bin/env bash
printf 'agent-runtime-setup: key=fixture binary=/cache/bin/agent-runtime-fixture\n'
printf 'orch-runtime-setup: key=fixture binary=/cache/bin/orch-runtime-fixture\n'
''')
        # The clone's runtime entries a stop runs on the host, each the binary
        # setup built for these sources, and agent-runtime's setup naming its
        # own: the prefix's group leader.
        self.executable(scripts / "orch-runtime", f'#!/bin/sh\nexec {shlex.quote(str(self.runtime_binary()))} "$@"\n')
        agent = source / ".agents/skills/agent-runtime/scripts"
        lead = shlex.quote(str(self.agent_runtime_binary()))
        self.executable(agent / "setup", f"#!/usr/bin/env bash\nprintf 'agent-runtime-setup: key=fixture binary=%s\\n' {lead}\n")
        self.executable(agent / "agent-runtime", f'#!/bin/sh\nexec {lead} "$@"\n')
        # append takes its lock through the clone's own installed lock library.
        self.copy_tree(PACKAGE / "scripts/lib", scripts / "lib")
        self.copy_tree(PACKAGE.parent / "mailbox/scripts", source / ".agents/skills/mailbox/scripts")
        self.executable(source / ".agents/skills/github/scripts/git-https-auth", '''#!/usr/bin/env bash
exec git "$@"
''')
        (source / ".kendex-generated.json").write_text('[\n  ".agents/skills/orch/scripts/lane-marker"\n]\n')
        (source / ".gitignore").write_text(".env.local\n.cache/\ntmp/\n")
        (source / "kendex.toml").write_text("")
        # Local clones read loose objects while later rows commit to this source.
        # A detached repack can remove an object between the clone's stat and link.
        for args in (("init", "-q"), ("config", "gc.auto", "0"),
                     ("config", "maintenance.auto", "false"), ("add", "."),
                     ("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "seed")):
            subprocess.run([self.env["REAL_GIT"], "-C", str(source), *args],
                           env=self.git_env, check=True, capture_output=True)
        (source / ".env.local").write_bytes(b"SECRET=private-fixture\n")
        # A source checkout can still hold the retired Linear store; a clone never receives it.
        retired = source / ".cache/linear"
        retired.mkdir(parents=True)
        (retired / "issues.json").write_text('{"cached":true}')
        machine_half = source / ".cache/kendex/lock-local.json"
        machine_half.parent.mkdir(parents=True)
        machine_half.write_text("this host's half of the install record")

    @staticmethod
    def read_input(path):
        metadata = path.stat()
        return path.read_bytes(), metadata.st_mode & 0o7777, metadata.st_atime_ns, metadata.st_mtime_ns

    @classmethod
    def capture_inputs(cls, root):
        def refuse(error):
            raise error

        entries = []
        for directory, _, files in os.walk(root, followlinks=True, onerror=refuse):
            directory = Path(directory)
            metadata = directory.stat()
            entries.append((directory.relative_to(root), None, metadata.st_mode & 0o7777,
                            metadata.st_atime_ns, metadata.st_mtime_ns))
            for name in files:
                path = directory / name
                entries.append((path.relative_to(root), *cls.read_input(path)))
        return tuple(entries)

    @staticmethod
    def install_inputs(entries, root):
        directories = []
        for relative, data, mode, atime, mtime in entries:
            path = root / relative
            if data is None:
                path.mkdir(parents=True, exist_ok=True)
                directories.append((path, mode, atime, mtime))
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
                path.chmod(mode)
                os.utime(path, ns=(atime, mtime))
        for path, mode, atime, mtime in reversed(directories):
            path.chmod(mode)
            os.utime(path, ns=(atime, mtime))

    def copy_tree(self, source, target, dirs_exist_ok=False):
        if target.exists() and not dirs_exist_ok:
            raise FileExistsError(target)
        if source not in self._tree_inputs:
            self._tree_inputs[source] = self.capture_inputs(source)
        self.install_inputs(self._tree_inputs[source], target)

    def copy_file(self, source, target):
        if source not in self._file_inputs:
            self._file_inputs[source] = self.read_input(source)
        self.install_inputs(((Path(target.name), *self._file_inputs[source]),), target.parent)

    def executable(self, path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(0o755)
        if path.name == "lane-host-ssh":
            self.install_provider_support(path)

    def install_provider_support(self, path):
        if path in self._provider_support:
            return
        library = path.parent / "lib"
        self.copy_tree(PACKAGE / "scripts/lib", library, dirs_exist_ok=True)
        self.copy_tree(PACKAGE.parent / "mailbox/scripts", path.parent.parent.parent / "mailbox/scripts", dirs_exist_ok=True)
        for name in ("orch-env", "git-context"):
            self.copy_file(PACKAGE / "scripts" / name, path.parent / name)
        # The archive root comes from the binary built for these sources.
        entry = path.parent / "orch-runtime"
        entry.write_text(f'#!/bin/sh\nexec {shlex.quote(str(self.runtime_binary()))} "$@"\n')
        entry.chmod(0o755)
        self._provider_support.add(path)

    def call(self, *args, data=b"", **env):
        if args[0] == "create":
            self.prepare_checkout()
        if args[0] in ("create", "status", "stop", "close"):
            self.install_provider_support(self.script)
        if args[0] in ("create", "close"):
            self.prepare_controller()
        return subprocess.run([str(self.script), *args], cwd=self.root, env={**self.env, **env}, input=data, capture_output=True)

    def create(self, *args, harness="claude", **env):
        return self.call("create", "--item", "TEST-1", "--repo", "owner/repo", "--harness", harness,
                         "--account", str(self.account), *args, **env)

    def expected_private_file(self):
        return (self.source / ".env.local").read_bytes() + f"LINEAR_APP_TOKEN='{WORKER_TOKEN}'\n".encode()

    def seed_hosted_checkout(self, *, real_worktree=False):
        """Build the Git prerequisites for a case that starts with an owned checkout."""
        clone = Path(self.row["clone"])
        self.git(self.source, "clone", "-q", "--config", "gc.auto=0", "--config",
                 "maintenance.auto=false", str(self.source), str(clone))
        if real_worktree:
            created = subprocess.run([str(clone / ".agents/skills/worktree/scripts/worktree"),
                                      "create", self.row["item"], "--hosted"],
                                     cwd=clone, env=self.env, check=True, capture_output=True, text=True)
            tree = Path(created.stdout.strip())
        else:
            tree = Path(str(clone) + "-worktree")
            self.git(clone, "worktree", "add", "-q", "--detach", str(tree))
            # The fixture worktree command identifies a detached tree by this record.
            tree.with_name(tree.name + ".item").write_text(self.row["item"] + "\n")
        (clone / ".git/lane-host-item").write_text(self.row["item"] + "\n")
        self.install_provider_support(self.script)
        return clone, tree

    def seed_source(self, relative, text):
        """Track one more render in the fixture origin, before any clone of it."""
        path = self.source / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        for args in (("add", "--", relative),
                     ("-c", "user.name=Test", "-c", "user.email=test@example.org",
                      "commit", "-qm", "seed render")):
            subprocess.run([self.env["REAL_GIT"], "-C", str(self.source), *args],
                           check=True, capture_output=True)

    def test_fixture_mutations_stay_in_their_case(self):
        def fresh_case():
            case = type(self)()
            self.addCleanup(case.doCleanups)
            case.setUp()
            return case

        peer = fresh_case()
        for case in (self, peer):
            case.prepare_controller()
            case.install_provider_support(case.script)
        provider = self.script.read_text()
        peer_head = subprocess.check_output([self.env["REAL_GIT"], "-C", str(peer.source), "rev-parse", "HEAD"])
        self.seed_source("case-only", "private source change\n")
        self.assertFalse((peer.source / "case-only").exists())
        self.assertEqual(subprocess.check_output([self.env["REAL_GIT"], "-C", str(peer.source), "rev-parse", "HEAD"]), peer_head)
        paths = (".git/config", "source/.git/config", "source/kendex.toml", "local account/auth.json",
                 "inventory.json", "bin/ssh", "orch/scripts/lane-host-ssh", "orch/scripts/lib/kendex-env.sh")
        expected = {relative: (peer.root / relative).read_bytes() for relative in paths}
        for relative in paths:
            with self.subTest(path=relative):
                (self.root / relative).write_bytes(b"private case mutation\n")
                self.assertEqual((peer.root / relative).read_bytes(), expected[relative])
        self.script.chmod(0o600)
        self.assertEqual(peer.script.stat().st_mode & 0o777, 0o755)
        (self.root / "calls").write_text("private command log\n")
        self.assertFalse((peer.root / "calls").exists())
        later = fresh_case()
        later.prepare_controller()
        later.install_provider_support(later.script)
        self.assertFalse((later.source / "case-only").exists())
        self.assertFalse((later.root / "calls").exists())
        self.assertEqual(json.loads(later.inventory.read_text()), [later.row])
        for relative in paths:
            if relative != "inventory.json":
                self.assertEqual((later.root / relative).read_bytes(), expected[relative])

        controls = [self.root / name / "orch/scripts/lane-host-ssh" for name in ("first-control", "second-control")]
        for path in controls:
            self.executable(path, provider)
        controls[0].write_text("private mutant\n")
        self.assertEqual(controls[1].read_text(), provider)
        libraries = [path.parent / "lib/kendex-env.sh" for path in controls]
        original = libraries[1].read_bytes()
        libraries[0].write_bytes(b"private library mutation\n")
        self.assertEqual(libraries[1].read_bytes(), original)
        self.assertEqual((peer.root / "orch/scripts/lib/kendex-env.sh").read_bytes(), original)
        # A shared inode is the defect this isolation assertion must detect.
        libraries[0].write_bytes(original)
        libraries[1].unlink()
        os.link(libraries[0], libraries[1])
        libraries[0].write_bytes(b"shared library mutation\n")
        with self.assertRaises(AssertionError):
            self.assertEqual(libraries[1].read_bytes(), original)

    def test_source_commits_keep_objects_available_to_local_clones(self):
        """A commit must not repack objects a local clone already enumerated."""
        pressure = self.root / "maintenance.gitconfig"
        pressure.write_text("[gc]\n\tauto = 1\n\tautoDetach = false\n[maintenance]\n\tauto = true\n"
                            '[maintenance "geometric-repack"]\n\tauto = 1\n')
        objects = []
        # Git's automatic loose-object threshold samples the 17 directory.
        for number in range(4096):
            text = f"clone maintenance object {number}\n"
            data = text.encode()
            oid = hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest()
            if oid.startswith("17"):
                self.seed_source(f"clone-object-{len(objects)}", text)
                objects.append(self.source / ".git/objects" / oid[:2] / oid[2:])
                if len(objects) == 2:
                    break
        self.assertEqual(len(objects), 2)

        def commit_preserves_enumerated_objects(text):
            self.seed_source("maintenance-trigger", text)
            for path in objects:
                self.assertTrue(path.is_file(), path)

        with mock.patch.dict(os.environ, GIT_CONFIG_GLOBAL=str(pressure), GIT_CONFIG_NOSYSTEM="1"):
            commit_preserves_enumerated_objects("protected source\n")
            cloned = self.create()
            self.assertEqual(cloned.returncode, 0, cloned.stderr)
            for index in range(len(objects)):
                path = f"clone-object-{index}"
                self.assertEqual((Path(self.row["clone"]) / path).read_bytes(), (self.source / path).read_bytes())
            # The control permits repacking only in this test's source.
            for key in ("gc.auto", "maintenance.auto"):
                subprocess.run([self.env["REAL_GIT"], "-C", str(self.source), "config", "--unset", key],
                               env=self.git_env, check=True, capture_output=True)
            with self.assertRaises(AssertionError):
                commit_preserves_enumerated_objects("unprotected source\n")
            self.assertTrue(all(not path.exists() for path in objects))

    def connection_reuse(self):
        """Model key exchanges at the OpenSSH option boundary, not real SSH latency."""
        self.executable(self.bin / "ssh", '''#!/usr/bin/env python3
import hashlib, os, pathlib, subprocess, sys
words = sys.argv[1:]
options = dict(words[i + 1].split("=", 1) for i, word in enumerate(words) if word == "-o")
target = words[words.index("--") + 1]
path = options.get("ControlPath")
socket = pathlib.Path(path.replace("%C", hashlib.sha1(target.encode()).hexdigest())) if path else None
reuse = options.get("ControlMaster") == "auto" and int(options.get("ControlPersist", "0")) > 20
if not reuse or socket is None or not socket.exists():
    with open(os.environ["SSH_TEST_EXCHANGES"], "a") as log:
        log.write("exchange\\n")
    if reuse and socket is not None:
        socket.touch()
child_env = {key: os.environ[key] for key in ("HOME", "PATH")}
sys.exit(subprocess.run([os.environ["SSH_TEST_BASH"], "-c", words[-1]], env=child_env).returncode)
''')
        path = self.root / "read-file"
        path.write_bytes(b"remote bytes\n")
        log = self.root / "exchanges"
        env = dict(SSH_TEST_EXCHANGES=str(log), SSH_TEST_BASH=shutil.which("bash"))
        for _ in range(2):
            result = self.call("cat", "--item", "TEST-1", str(path), **env)
            self.assertEqual((result.returncode, result.stdout), (0, path.read_bytes()), result.stderr)
        return log, path, env

    def test_cat_reuses_connection_and_reconnects_after_socket_removal(self):
        log, path, env = self.connection_reuse()
        self.assertEqual(log.read_text().splitlines(), ["exchange"])
        directory = self.root / ".cache/kendex-ssh"
        self.assertEqual(directory.stat().st_mode & 0o777, 0o700)
        for socket in directory.iterdir():
            socket.unlink()
        result = self.call("cat", "--item", "TEST-1", str(path), **env)
        self.assertEqual((result.returncode, result.stdout), (0, path.read_bytes()), result.stderr)
        self.assertEqual(log.read_text().splitlines(), ["exchange", "exchange"])

    def test_control_cat_without_connection_reuse_exchanges_each_time(self):
        original = self.script.read_text()
        rule = '"ControlMaster=auto"'
        self.assertEqual(original.count(rule), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(rule, '"ControlMaster=no"'))
            log, _, _ = self.connection_reuse()
        self.assertEqual(log.read_text().splitlines(), ["exchange", "exchange"])

    def test_prepare_reuse_and_account_protocol(self):
        first = self.create()
        self.assertEqual(first.returncode, 0, first.stderr)
        clone = Path(self.row["clone"])
        self.assertEqual((clone / ".env.local").read_bytes(), self.expected_private_file())
        self.assertFalse((clone / ".cache/linear").exists())
        self.assertFalse((clone / ".cache/kendex/lock-local.json").exists())
        calls = (self.root / "calls").read_text()
        self.assertNotIn("claude-secret-fixture", calls)
        self.assertNotIn("private-fixture", calls)
        self.assertNotIn(b"CLAUDE_CONFIG_DIR", first.stdout)
        fields = dict(word.split("=", 1) for word in first.stdout.decode().strip().split("\t"))
        self.assertEqual(fields["ssh-target"], "lane.example")
        self.assertEqual(fields["path"], self.row["clone"] + "-worktree")
        self.assertEqual(self.create().returncode, 75)
        (clone / ".git/lane-host-item").write_text("OTHER-1\n")
        self.assertEqual(self.create("--reuse").returncode, 75)
        (clone / ".git/lane-host-item").write_text("TEST-1\n")
        for flag in ("--reuse", "--relaunch"):
            with self.subTest(flag=flag):
                again = self.create(flag)
                self.assertEqual((again.returncode, again.stdout), (0, first.stdout), again.stderr)
        result = self.create("--reuse", harness="codex")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(b"CODEX_HOME", result.stdout)
        self.assertEqual((Path(self.row["account"]) / "auth.json").read_bytes(), (self.account / "auth.json").read_bytes())
        self.assertFalse((clone / ".cache/linear").exists())
        auth = self.account / "auth.json"
        auth.write_bytes(PI_AUTH)
        ssh = self.bin / "ssh"
        transport = ssh.with_name("ssh-fixture")
        ssh.rename(transport)
        # A concurrent replacement after the first SSH call begins must
        # leave the upload on the bytes the provider checked.
        self.executable(ssh, f"#!/bin/bash\nprintf %s {shlex.quote(CODEX_AUTH.decode())} "
                             f"> {shlex.quote(str(auth))}\nexec {shlex.quote(str(transport))} \"$@\"\n")
        result = self.create("--reuse", harness="pi")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(auth.read_bytes(), CODEX_AUTH)
        self.assertEqual((Path(self.row["account"]) / "auth.json").read_bytes(), PI_AUTH)
        self.assertIn(b"PI_CODING_AGENT_DIR", result.stdout)
        # The root the launch reads the lane's Pi settings under.
        fields = dict(word.split("=", 1) for word in result.stdout.decode().strip().split("\t"))
        self.assertEqual(fields["pi-root"], self.row["account"])
        self.assertNotIn("pi-root", dict(word.split("=", 1) for word in first.stdout.decode().strip().split("\t")))
        # The tree carries the render its base branch commits and the host
        # carries the Pi packages, so no create, fresh or reused, runs either.
        verbs = {line.split()[1] for line in (self.root / "calls").read_text().splitlines()
                 if line.startswith("kendex ")}
        self.assertEqual(verbs & {"refresh", "update-pi"}, set())

    def test_incompatible_account_auth_refuses_create_before_ssh(self):
        remote = Path(self.row["account"]) / "auth.json"
        remote.parent.mkdir()
        remote.write_bytes(PI_AUTH)
        for case, harness, data in (("Codex for Pi", "pi", CODEX_AUTH), ("Pi for Codex", "codex", PI_AUTH),
                                    ("malformed for Pi", "pi", b"{incomplete")):
            with self.subTest(case=case):
                (self.account / "auth.json").write_bytes(data)
                refused = self.create(harness=harness)
                self.assertEqual((refused.returncode, refused.stdout), (1, b""), refused.stderr)
                self.assertTrue(refused.stderr.startswith(f"lane-host-ssh: account-auth-format harness={harness} ".encode()),
                                refused.stderr)
                self.assertFalse((self.root / "calls").exists())
                self.assertEqual(remote.read_bytes(), PI_AUTH)

    def test_static_worker_linear_credentials(self):
        """Follow a controller-side secret read through fresh setup and reuse."""
        self.real_worktree_source("")
        self.copy_tree(PACKAGE.parent / "linear", self.source / ".agents/skills/linear")
        self.copy_tree(PACKAGE.parent / "github", self.source / ".agents/skills/github", dirs_exist_ok=True)
        self.git(self.source, "add", "--", ".agents")
        self.seed_source(".gitignore", (self.source / ".gitignore").read_text() + "controller.env\n")
        settings = (self.source / "kendex.settings.toml").read_text()
        self.seed_source("kendex.settings.toml", settings + '''WORKTREE_COPIES = ".env.local"
KENDEX_ENV_FILE = "controller.env"
LINEAR_APP_TOKEN = "settings-controller-fixture"
LINEAR_ISSUE_TEAM_POLICY = "workspace"
WORKTREE_SETUP_CMD = 'mkdir -p tmp && .agents/skills/linear/scripts/linear.sh issues get TEST-1 --format raw > tmp/setup-read'
''')
        self.publication.write_text("LINEAR_WORKER_APP_TOKEN='op://fixture/worker/token'\n")
        self.executable(self.bin / "op", '''#!/usr/bin/env bash
set -eu
[[ "$*" == "read op://fixture/worker/token" ]]
cat -- "$SSH_TEST_PUBLISHED_TOKEN"
''')
        published = self.root / "published"
        published.write_text(WORKER_TOKEN + "\n")
        self.env["SSH_TEST_PUBLISHED_TOKEN"] = str(published)
        original = self.bin / "ssh"
        transport = original.read_text()
        anchor = 'exec bash -c "${!#}"'
        self.assertEqual(transport.count(anchor), 1)
        original.write_text(transport.replace(anchor, '''if compgen -e | grep -E '^LINEAR_(API_KEY(_OVERRIDE)?|APP_TOKEN|APP_ASSIGNABLE_CLIENT_ID|CLIENT_(ID|SECRET)|WORKER_APP_TOKEN)$'; then
  exit 97
fi
''' + anchor))
        controller = b"".join((
            b"\tLINEAR_APP_TOKEN='controller-app-fixture'\r\n",
            b" export\t\v\fLINEAR_API_KEY=controller-key-fixture # private\n",
            b"LINEAR_API_KEY_OVERRIDE=controller-override-fixture\n",
            b"LINEAR_CLIENT_ID=controller-id-fixture\n",
            b"LINEAR_CLIENT_SECRET=controller-secret-fixture\n",
            b"LINEAR_APP_ASSIGNABLE_CLIENT_ID=assignable-fixture\n",
            b"LINEAR_WORKER_APP_TOKEN=stale-publication-fixture",
        ))
        unrelated = b"# private settings\r\n  LINEAR_TEAM_PREFIX=TEST\r\nEXAMPLE='keep bytes'\n"
        (self.source / ".env.local").write_bytes(unrelated + controller)
        self.executable(self.bin / "curl", "#!/usr/bin/env python3\n" + r'''
import json
import os
from pathlib import Path
import sys

fields = [line.split(" = ", 1) for line in sys.stdin.read().splitlines()]
authorization, = [json.loads(value) for key, value in fields
                  if key == "header" and value.startswith('"Authorization: ')]
data, = [json.loads(json.loads(value)) for key, value in fields if key == "data"]
query = data["query"]
with Path(os.environ["SSH_TEST_LINEAR_CALLS"]).open("a") as calls:
    print(json.dumps(data), file=calls)
expected = Path(os.environ["SSH_TEST_PUBLISHED_TOKEN"]).read_text().strip()
issue = {"id": "issue-1", "identifier": "TEST-1", "title": "Fixture",
         "description": "", "team": {"id": "1d2c3b4a-5e6f-4a7b-8c9d-0e1f2a3b4c5d",
                                     "key": "TEST", "name": "Fixture team"},
         "state": {"name": "Todo", "type": "unstarted"},
         "children": {"nodes": [], "pageInfo": {"hasNextPage": False}}}
if authorization != "Authorization: Bearer " + expected:
    reply, status = {"errors": [{"message": "unexpected actor"}]}, 401
elif "query GetIssue" in query or "query IssueTeam" in query:
    reply, status = {"data": {"issue": issue}}, 200
elif "query GetState" in query:
    reply, status = {"data": {"workflowStates": {"nodes": [{"id": "state-review", "type": "started"}],
                                                "pageInfo": {"hasNextPage": False}}}}, 200
elif "commentCreate(input:" in query:
    comment = {"id": "comment-1", "body": data["variables"]["input"]["body"],
               "user": {"name": "Fixture worker app"}, "issue": {"identifier": "TEST-1"}}
    reply, status = {"data": {"commentCreate": {"success": True, "comment": comment}}}, 200
elif "issueUpdate(id:" in query:
    reply, status = {"errors": [{"message": "forbidden", "extensions": {"code": "FORBIDDEN"}}]}, 200
else:
    reply, status = {"errors": [{"message": "unexpected operation"}]}, 400
print(json.dumps(reply) + "___HTTP_CODE___" + str(status), end="")
''')
        calls = self.root / "linear-calls"
        self.env["SSH_TEST_LINEAR_CALLS"] = str(calls)
        hostile_environment = dict(LINEAR_APP_TOKEN="inherited-controller-app",
                                   LINEAR_WORKER_APP_TOKEN="inherited-stale-worker-app",
                                   LINEAR_CLIENT_ID="inherited-controller-id",
                                   LINEAR_CLIENT_SECRET="inherited-controller-secret",
                                   LINEAR_API_KEY="inherited-controller-key",
                                   LINEAR_API_KEY_OVERRIDE="inherited-controller-override")
        clone = Path(self.row["clone"])
        retained = unrelated + b"WORKER_LOCAL='keep this setting'\n"
        tree = None
        for flags, token in (((), WORKER_TOKEN), (("--reuse",), "worker-token-rotated")):
            with self.subTest(flags=flags):
                published.write_text(token + "\n")
                if tree is not None:
                    settings = (self.source / "kendex.settings.toml").read_text()
                    self.seed_source("kendex.settings.toml", settings.replace('WORKTREE_COPIES = ".env.local"', 'WORKTREE_COPIES = ""', 1))
                    (tree / ".env.local").write_bytes(retained + controller)
                made = self.create(*flags, **hostile_environment)
                self.assertEqual(made.returncode, 0, made.stderr)
                tree = Path(self.fields(made.stdout)["path"])
                for checkout in (clone, tree):
                    private = checkout / ".env.local"
                    other_settings = retained if flags and checkout == tree else unrelated
                    self.assertTrue(private.read_bytes() == other_settings + f"LINEAR_APP_TOKEN='{token}'\n".encode(),
                                    f"credential projection differs at {private}")
                    self.assertEqual(private.stat().st_mode & 0o777, 0o600)
                for record in (made.stdout, made.stderr, (self.root / "calls").read_bytes(),
                               (clone / ".git/lane-launch/test-1.json").read_bytes()):
                    self.assertNotIn(token.encode(), record)
                    self.assertNotIn(b"controller-app-fixture", record)
                self.assertEqual(json.loads((tree / "tmp/setup-read").read_text())["issue"]["identifier"], "TEST-1")
        self.assertEqual((self.source / ".env.local").read_bytes(), unrelated + controller)
        (tree / "controller.env").write_bytes(controller + b"\n")
        linear = tree / ".agents/skills/linear/scripts/linear.sh"

        def request(*args):
            return subprocess.run([str(linear), *args], cwd=tree,
                                  env={**self.env, **hostile_environment}, capture_output=True, timeout=30)

        read = request("issues", "get", "TEST-1", "--format", "raw")
        self.assertEqual(read.returncode, 0, read.stderr)
        self.assertEqual(json.loads(read.stdout)["issue"]["identifier"], "TEST-1")
        comment = request("comments", "create", "TEST-1", "--body", "Fixture update", "--no-attribution")
        self.assertEqual(comment.returncode, 0, comment.stderr)
        self.assertEqual(json.loads(comment.stdout)["data"]["comment"]["user"]["name"], "Fixture worker app")
        denied = request("issues", "update", "TEST-1", "--state", "In Review", "--format", "raw")
        self.assertNotEqual(denied.returncode, 0, denied.stderr)
        attempted = [json.loads(line) for line in calls.read_text().splitlines()
                     if "issueUpdate(id:" in line]
        self.assertEqual([call["variables"]["input"]["stateId"] for call in attempted], ["state-review"], denied.stderr)
        self.assertEqual(json.loads(denied.stderr)["error"], "forbidden")

        # A legacy clone and a provisioned file with its token removed must
        # refuse before any API call, even with usable-looking broader auth.
        count = calls.stat().st_size
        marker = clone / ".git/lane-host-linear"
        for legacy in (False, True):
            (clone / ".env.local").write_bytes(controller if legacy else unrelated)
            if legacy:
                marker.unlink()
            missing = request("issues", "get", "TEST-1", "--format", "raw")
            self.assertNotEqual(missing.returncode, 0)
            self.assertIn(b"credential=hosted-worker-token-missing", missing.stderr)
            self.assertEqual(calls.stat().st_size, count)

        # The synced clone has the new Linear renderer, but the dirty
        # worktree can retain an older copy during an unrebased relaunch.
        common = tree / ".agents/skills/linear/scripts/lib/common.sh"
        executed = self.root / "old-render-executed"
        common.write_text(f"printf executed > {shlex.quote(str(executed))}\nprintf '%s\\n' hosted-worker-auth\n")
        settings_before = (clone / ".env.local").read_bytes()
        stale = self.create("--relaunch", **hostile_environment)
        self.assertNotEqual(stale.returncode, 0)
        self.assertIn(b"cause=lane-host-ssh: linear-host-render-outdated ", stale.stderr)
        self.assertFalse(executed.exists())
        self.assertEqual((clone / ".env.local").read_bytes(), settings_before)
        self.assertEqual(calls.stat().st_size, count)

    def test_static_create_refuses_missing_worker_credential_before_ssh(self):
        self.controller_settings.write_text(self.controller_settings.read_text()
                                            + 'LINEAR_WORKER_APP_TOKEN = "tracked-stale-worker"\n')
        self.publication.unlink()
        for options in ((), ("--reuse",)):
            with self.subTest(options=options):
                log = self.root / "calls"
                offset = log.stat().st_size if log.exists() else 0
                refused = self.create(*options, LINEAR_WORKER_APP_TOKEN="inherited-stale-worker",
                                      LINEAR_APP_TOKEN="controller-only-fixture")
                self.assertNotEqual(refused.returncode, 0)
                self.assertTrue(refusals(refused.stderr, "linear-worker-credential-missing"))
                self.assertEqual(log.stat().st_size if log.exists() else 0, offset)
                if not options:
                    default_env = self.controller / ".env.local"
                    default_env.unlink()
                    default_env.write_text(f"LINEAR_WORKER_APP_TOKEN={WORKER_TOKEN}\n")
                    selected = self.controller_settings.read_text()
                    self.controller_settings.unlink()
                    created = self.create()
                    self.assertEqual(created.returncode, 0, created.stderr)
                    self.controller_settings.write_text(selected)

    def test_static_create_names_a_failed_worker_token_read_before_ssh(self):
        """A failed `op read` of the published reference refuses with the
        reader's own cause and exit status."""
        self.publication.write_text("LINEAR_WORKER_APP_TOKEN=op://fixture/worker/token\n")
        self.executable(self.bin / "op", "#!/bin/sh\nexit 3\n")
        log = self.root / "calls"
        offset = log.stat().st_size if log.exists() else 0
        refused = self.create()
        self.assertNotEqual(refused.returncode, 0)
        fields = refusals(refused.stderr, "linear-worker-credential-unreadable")
        self.assertTrue(fields, refused.stderr)
        self.assertIn(b"cause=reader-exit", fields[-1])
        self.assertIn(b"status=3", fields[-1])
        self.assertEqual(log.stat().st_size if log.exists() else 0, offset)

    def test_static_create_refuses_an_unusable_selected_publication_before_ssh(self):
        """The publication the controller's settings select, beside its
        .env.local, is admitted as a confined launch admits its private file:
        a byte order mark refuses, and so does a link to no file."""
        for name, plant in (("byte order mark", lambda: self.publication.write_bytes(
                                b"\xef\xbb\xbfLINEAR_WORKER_APP_TOKEN=" + WORKER_TOKEN.encode() + b"\n")),
                            ("dangling link", lambda: self.publication.symlink_to(self.controller / "gone.env"))):
            with self.subTest(name=name):
                self.publication.unlink()
                plant()
                log = self.root / "calls"
                offset = log.stat().st_size if log.exists() else 0
                refused = self.create()
                self.assertNotEqual(refused.returncode, 0)
                fields = refusals(refused.stderr, "linear-worker-credential-unreadable")
                self.assertTrue(fields, refused.stderr)
                self.assertIn(b"lane-settings-invalid" if name == "byte order mark" else b"cause=unresolved-link",
                              b" ".join(fields[-1]))
                self.assertEqual(log.stat().st_size if log.exists() else 0, offset)

    def test_static_github_create_needs_no_linear_publication(self):
        self.publication.unlink()
        (self.source / ".env.local").write_text("SECRET=private-fixture\nLINEAR_APP_TOKEN=controller-only-fixture\n")
        repo_hash = subprocess.run([self.env["REAL_GIT"], "hash-object", "--stdin"], input=b"owner/repo",
                                   env=self.git_env, check=True, capture_output=True).stdout.decode().strip()
        for item in ("issue-1", f"verify-gh-{repo_hash}-1-box-3"):
            with self.subTest(item=item):
                self.row.update(item=item, clone=str(self.root / item))
                self.inventory.write_text(json.dumps([self.row]))
                made = self.call("create", "--item", item, "--repo", "owner/repo",
                                 "--harness", "claude", "--account", str(self.account))
                self.assertEqual(made.returncode, 0, made.stderr)
                private = Path(self.row["clone"]) / ".env.local"
                self.assertEqual(private.read_bytes(), b"SECRET=private-fixture\n")

    def test_static_reuse_refreshes_legacy_linear_copy_through_directory_alias(self):
        self.assert_legacy_linear_alias_refreshed(remove_declaration=False)

    def test_static_reuse_retries_linear_copy_cleanup_after_rebase_removes_declaration(self):
        self.assert_legacy_linear_alias_refreshed(remove_declaration=True)

    def assert_legacy_linear_alias_refreshed(self, *, remove_declaration):
        self.real_worktree_source("ui/node_modules")
        self.fake_npm()
        settings = (self.source / "kendex.settings.toml").read_text()
        copy_settings = settings + 'WORKTREE_COPIES = "alias/.env.local"\n'
        self.seed_source("kendex.settings.toml", copy_settings)
        ignored = (self.source / ".gitignore").read_text()
        self.seed_source(".gitignore", ignored + "alias\nui/node_modules/\n")
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
        made = self.create()
        self.assertEqual(made.returncode, 0, made.stderr)
        clone = Path(self.row["clone"])
        tree = Path(self.fields(made.stdout)["path"])
        alias = clone / "alias"
        alias.symlink_to(".", target_is_directory=True)
        other = b"SECRET=retained-private-fixture\n"
        legacy = other + b"LINEAR_APP_TOKEN='old-controller-fixture'\n"
        (clone / ".env.local").write_bytes(legacy)
        copied = subprocess.run([str(clone / ".agents/skills/worktree/scripts/worktree"),
                                 "fix-links", str(tree)], cwd=clone, env=self.env, capture_output=True)
        self.assertEqual(copied.returncode, 0, copied.stderr)
        private = tree / "alias/.env.local"
        self.assertFalse(private.is_symlink())
        self.assertEqual(private.read_bytes(), legacy)

        # Fail after rebase and before reading the old copy. A fresh attempt
        # has neither the old clone declaration nor the old worktree one.
        if remove_declaration:
            self.seed_source("kendex.settings.toml", settings)
            git = self.bin / "git"
            transport = git.read_text()
            anchor = 'exec "$REAL_GIT" "$@"'
            self.assertEqual(transport.count(anchor), 1)
            git.write_text(transport.replace(anchor, '''if [[ -n "${SSH_TEST_LINEAR_CLEANUP_REFUSAL:-}" &&
      "${4:-}" == ls-files && "${6:-}" == alias/.env.local ]]; then
  touch -- "$SSH_TEST_LINEAR_CLEANUP_REFUSAL"
  exit 1
fi
''' + anchor))
            interrupted = self.root / "linear-cleanup-interrupted"
            refused = self.create("--reuse", SSH_TEST_LINEAR_CLEANUP_REFUSAL=str(interrupted))
            self.assertEqual(refused.returncode, 1, refused.stderr)
            self.assertTrue(interrupted.exists())
            self.assertEqual(private.read_bytes(), legacy)
            for checkout in (clone, tree):
                self.assertEqual(self.git(checkout, "show", "HEAD:kendex.settings.toml").decode(), settings)

        # The install failure stops final setup from hiding a stale copy by
        # recreating it. The migration has already replaced its credential.
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3, "changed": 1}\n')
        refused = self.create("--reuse", SSH_TEST_NPM_FAIL="7")
        self.assertEqual(refused.returncode, 7, refused.stderr)
        expected_settings = settings if remove_declaration else copy_settings
        for checkout in (clone, tree):
            self.assertEqual(self.git(checkout, "show", "HEAD:kendex.settings.toml").decode(), expected_settings)
        expected_private = other if remove_declaration else other + f"LINEAR_APP_TOKEN='{WORKER_TOKEN}'\n".encode()
        self.assertEqual(private.read_bytes(), expected_private)
        self.assertEqual(private.stat().st_mode & 0o777, 0o600)
        self.assertEqual(os.readlink(alias), ".")

    def test_create_places_per_harness_pre_approval(self):
        """The overseer's trust file lands where each harness reads it; Claude's merges."""
        seed = b'{"userID": "kept", "projects": {"/c": {"allowedTools": ["Bash"], "hasTrustDialogAccepted": false}}}'
        merged = {"userID": "kept", "hasCompletedOnboarding": True, "projects": {"/c": {"allowedTools": ["Bash"], "hasTrustDialogAccepted": True}}}
        rows = (("claude", ".claude.json", self.root / ".claude.json", b'{"hasCompletedOnboarding": true, "projects": {"/c": {"hasTrustDialogAccepted": true}}}', json.loads, merged),
                ("codex", "config.toml", Path(self.row["account"]) / "config.toml", b'[projects."/c"]\ntrust_level = "trusted"\n', bytes, None),
                ("pi", "trust.json", Path(self.row["account"]) / "trust.json", b'{"/c": true}\n', bytes, None))
        (self.account / "lane-host").mkdir()
        (self.account / "lane-host/.claude.json").write_bytes(rows[0][3])
        fresh = self.create("--reuse")
        self.assertEqual(fresh.returncode, 0, fresh.stderr)
        self.assertEqual(json.loads((self.root / ".claude.json").read_bytes()), json.loads(rows[0][3]))
        (self.root / ".claude.json").write_bytes(seed)
        for harness, name, landed, data, parse, expected in rows:
            with self.subTest(harness=harness):
                if harness == "pi":
                    (self.account / "auth.json").write_bytes(PI_AUTH)
                (self.account / "lane-host" / name).write_bytes(data)
                result = self.create("--reuse", harness=harness)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(parse(landed.read_bytes()), expected or data)

    def test_create_runs_copilot_on_its_stored_login(self):
        """A copilot lane copies no credential, and its provider selects COPILOT_HOME on the prefix and names it as copilot-home."""
        before = sorted(p.name for p in Path(self.row["account"]).iterdir()) if Path(self.row["account"]).exists() else []
        result = self.create(harness="copilot")
        self.assertEqual(result.returncode, 0, result.stderr)
        fields = dict(word.split("=", 1) for word in result.stdout.decode().strip().split("\t"))
        # The home the launcher installs the context reader into and finds the hooks under.
        self.assertEqual(fields["copilot-home"], self.row["account"])
        # The launcher's model-list read signs in as the lane does, and its
        # process group never becomes the lane's recorded one.
        group = Path(self.row["clone"] + "/.git/lane-host-pid")
        command = "cd / && exec sh -c " + shlex.quote('printf "%s\\n%s" "$COPILOT_HOME" "$ORCH_STATE_DIR"')
        read = subprocess.run(["bash", "-c", fields["read-prefix"] + " " + shlex.quote(command)],
                              env={**self.env, "HOME": str(self.root)}, capture_output=True, start_new_session=True)
        self.assertEqual(read.stdout.decode(), self.row["account"] + "\n" + fields["path"] + "/tmp", read.stderr)
        self.assertFalse(group.exists(), "the read recorded a process group")
        command = "cd / && exec sh -c " + shlex.quote('printf "%s" "$COPILOT_HOME"')
        run = subprocess.run(["bash", "-c", fields["remote-prefix"] + " " + shlex.quote(command)],
                             env={**self.env, "HOME": str(self.root)}, capture_output=True, start_new_session=True)
        after = sorted(p.name for p in Path(self.row["account"]).iterdir()) if Path(self.row["account"]).exists() else []
        self.assertEqual(after, before)
        self.assertEqual(run.stdout.decode(), self.row["account"], run.stderr)
        self.assertTrue(group.exists(), "the lane's own prefix records its group where the read was checked")

    def worktree_root(self):
        return Path(subprocess.run([self.env["REAL_GIT"], "-C", self.row["clone"] + "-worktree",
                                    "rev-parse", "--show-toplevel"],
                                   check=True, capture_output=True).stdout.decode().strip())

    def test_create_marks_the_lane_for_its_mail_hook(self):
        self.assertEqual(self.create().returncode, 0)
        root = subprocess.run([self.env["REAL_GIT"], "-C", self.row["clone"] + "-worktree", "rev-parse", "--show-toplevel"],
                              check=True, capture_output=True).stdout
        marker = Path(self.row["clone"]) / ".git/lane-mail/test-1"
        self.assertEqual(marker.read_bytes(), root)
        launch = Path(self.row["clone"]) / ".git/lane-launch/test-1.json"
        self.assertEqual(json.loads(launch.read_text()), {"identity_file": self.row["clone"] + "/.git/lane-host-pid",
                                                          "runtime": "/cache/bin/orch-runtime-fixture"})
        # The lane's own mailbox directory, in the item's own spelling: the
        # turn-end hook resolves the item by it, so a lane nobody has messaged
        # is still judged on its handoff marks.
        self.assertTrue((self.worktree_root() / "tmp/lane-mail/TEST-1").is_dir())

    def native_model_switch(self, control="", recovery_fault=""):
        """SSH create, its native prefix, the installed hook and host state read."""
        hook = PACKAGE.parents[1] / "hooks/lane-mail-check.sh"
        hook_text = hook.read_text()
        for name in ("orch-env", "git-context"):
            relative = ".agents/skills/orch/scripts/" + name
            self.executable(self.source / relative, (PACKAGE / "scripts" / name).read_text())
            self.seed_source(relative, (PACKAGE / "scripts" / name).read_text())
        for library in (PACKAGE.parent / "github/scripts/lib").glob("*.sh"):
            self.seed_source(".agents/skills/github/scripts/lib/" + library.name, library.read_text())
        # The hook's store reads and writes are the runtime's: the checkout's
        # entry runs the binary setup built for these sources.
        runtime = self.runtime_binary()
        self.assertTrue(os.access(runtime, os.X_OK), f"{runtime}: run skills/orch/scripts/setup first")
        self.seed_source(".claude/hooks/lane-mail-check.sh", hook_text)
        made = self.create()
        self.assertEqual(made.returncode, 0, made.stderr)
        fields = dict(field.split("=", 1) for field in made.stdout.decode().strip().split("\t"))
        path = Path(fields["path"])
        marker = Path(self.row["clone"]) / ".git/lane-mail/test-1"
        self.assertEqual(marker.read_bytes(), (str(path) + "\n").encode())
        launch = Path(self.row["clone"]) / ".git/lane-launch/test-1.json"
        if control != "producer":
            # The controller uses the marker owner to add the recorded model,
            # then verifies it through the existing put/read-back transport.
            contents = subprocess.check_output([str(PACKAGE / "scripts/lane-marker"), "--launch-contents",
                                               launch.read_text(), "claude-fable-5-1"], env=self.env)
            written = self.call("put", "--item", "TEST-1", str(launch), data=contents)
            self.assertEqual(written.returncode, 0, written.stderr)
            reading = self.call("cat", "--item", "TEST-1", str(launch))
            self.assertEqual((reading.returncode, reading.stdout), (0, contents), reading.stderr)
        if not control:
            self.assertEqual(json.loads(reading.stdout), {"model": "claude-fable-5-1",
                                                  "identity_file": self.row["clone"] + "/.git/lane-host-pid",
                                                  "runtime": "/cache/bin/orch-runtime-fixture"})
        if not control and not recovery_fault:
            # A private-file value the settings load skips is told beside
            # every runtime answer, the standing item's init refusal included.
            (path / ".env.local").write_text("GH_TOKEN=$(printf example)\n")
        planted = None
        if recovery_fault == "handoff":
            # The runtime's handoff write refuses inside this invocation: the
            # standing record the switch carries forward names a round the
            # item never ran, so record-handoff answers round-unknown. No
            # verb writes such a record, so it is planted into the file the
            # runtime's init wrote. The model check and the notice slot stay
            # the runtime's real writes.
            planted = {"round_id": "pruned-round", "merged": [], "remaining": ["old"], "branch": "b",
                       "worktree": str(path), "open_pr": None, "traps": []}
            done = subprocess.run([str(path / ".agents/skills/orch/scripts/orch-runtime"), "--state-dir", str(path / "tmp"),
                                   "state", "init", "--item", "TEST-1"], cwd=path, env=self.env, capture_output=True)
            self.assertEqual(done.returncode, 0, done.stderr)
            record = item_record(path / "tmp")
            record.write_text(json.dumps({**json.loads(record.read_text()), "handoff": planted}) + "\n")
        # The prefix execs this native process. Block TERM until its callback
        # returns so the fixture can report the hook result before exiting.
        native = self.bin / "claude"
        shutil.copyfile(sys.executable, native)
        native.chmod(0o755)
        driver = self.root / "native-model.py"
        driver.write_text('''import json, os, signal, subprocess, sys
signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGTERM})
event = json.dumps({"hook_event_name":"PostModelSwitch", "session_id":"native-session", "to_model":"claude-sonnet-4-6"})
reply = subprocess.run([os.environ["REAL_BASH"], os.path.abspath(".claude/hooks/lane-mail-check.sh")], input=event, text=True, capture_output=True)
print(json.dumps({"exit":reply.returncode, "stdout":reply.stdout, "stderr":reply.stderr}), flush=True)
signal.sigwait({signal.SIGTERM})
''')
        command = fields["remote-prefix"] + " " + shlex.quote("exec " + shlex.join([str(native), str(driver)]))
        env = {key: value for key, value in self.env.items()
               if not key.startswith(("ORCH_", "TMUX", "LANE_MAIL_", "CLAUDE_", "ANTHROPIC_"))}
        env.update(REAL_BASH=shutil.which("bash"), CLAUDE_PROJECT_DIR=str(path), LANE_MAIL_ITEM="TEST-1")
        child = subprocess.Popen([env["REAL_BASH"], "-c", command], cwd=path, env=env,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        try:
            import select
            ready, _, _ = select.select([child.stdout], [], [], 20)
            self.assertTrue(ready, "native callback did not return before its parent deadline")
            reply = json.loads(child.stdout.readline())
            self.assertEqual(reply["exit"], 0, reply)
            self.assertTrue(item_record(path / "tmp").exists(), reply)
            state = json.loads(item_record(path / "tmp").read_text())
            read = self.hosted_state_read(path)
            self.assertEqual(read.returncode, 0, read.stderr)
            self.assertEqual(json.loads(read.stdout), state)
            if recovery_fault == "handoff":
                self.assert_native_model_check(state)
                self.assertEqual({key: state["handoff"].get(key) for key in planted}, planted,
                                 "a refused handoff write leaves the standing record")
                self.assertIsNone(child.poll(), "a failed handoff write ended its predecessor")
                self.assertFalse((path / "tmp/model-recovery-TEST-1.log").exists(),
                                 "a failed handoff write dispatched recovery")
                self.assertIn("lane-mail-check: model-unavailable=handoff-unwritten", reply["stdout"])
            elif control == "producer":
                self.assertEqual(state["model_checks"]["native-session"]["outcome"], "unavailable")
                self.assertIsNone(child.poll())
                with self.assertRaises(AssertionError):
                    self.assert_native_model_handoff(state)
            else:
                self.assert_native_model_handoff(state)
                child.wait(timeout=20)
                self.assertEqual(child.returncode, 0)
                self.assertFalse((path / "tmp/workflow-state-oversee.json").exists())
        finally:
            child.terminate()
            try:
                child.communicate(timeout=20)
            except subprocess.TimeoutExpired:
                child.kill()
                child.communicate()

    def assert_native_model_handoff(self, state):
        self.assertEqual(state.get("handoff", {}).get("cause"), "model-switched")
        self.assertEqual(state["handoff"]["model"], "claude-fable-5-1")
        self.assert_native_model_check(state)
        # Marked started before the stop, so a switch acquired again is the
        # same recovery, never a second one.
        self.assertIs(state["model_checks"]["native-session"].get("recovery_started"), True)

    def assert_native_model_check(self, state):
        check = state["model_checks"]["native-session"]
        self.assertEqual((check["outcome"], check["launched"], check["observed"]),
                         ("switched", "claude-fable-5-1", "claude-sonnet-4-6"))
        self.assertTrue(check["launch_identity"]["launch"]["pid"])
        self.assertTrue(check["launch_identity"]["launch"]["start"])

    def test_native_model_recovery_failures(self):
        self.native_model_switch(recovery_fault="handoff")

    def test_native_model_marker_handoff(self):
        self.native_model_switch()

    def test_native_model_marker_controls(self):
        for control in ("producer",):
            with self.subTest(control=control):
                case = type(self)()
                self.addCleanup(case.doCleanups)
                scratch = tempfile.TemporaryDirectory()
                self.addCleanup(scratch.cleanup)
                case.control_scratch = Path(scratch.name)
                case.setUp()
                case.native_model_switch(control)

    def test_create_marks_a_worktree_whose_tmp_is_a_symlink(self):
        # skills/worktree's WORKTREE_SYMLINKS makes this shape, and lane-mail
        # has always read a mailbox through it. The remote step is the owner's,
        # so the launch follows the owner's containment and not one of its own.
        self.assertEqual(self.create().returncode, 0)
        worktree = self.worktree_root()
        shutil.rmtree(worktree / "tmp")
        scratch = self.root / "linked-scratch"
        scratch.mkdir()
        (worktree / "tmp").symlink_to(scratch)
        (Path(self.row["clone"]) / ".git/lane-mail/test-1").unlink()
        self.assertEqual(self.create("--reuse").returncode, 0)
        self.assertTrue((Path(self.row["clone"]) / ".git/lane-mail/test-1").is_file())
        self.assertTrue((scratch / "lane-mail/TEST-1").is_dir())

    def test_create_names_a_clone_without_the_marker_writer(self):
        # The sync-base step guards its own exec; this one does too, because by
        # here create has made the worktree and written .git/lane-host-item, so
        # bash's 127 would leave a half-created lane with nothing naming what
        # the clone is missing.
        self.assertEqual(self.create().returncode, 0)
        marker = Path(self.row["clone"]) / ".agents/skills/orch/scripts/lane-marker"
        # The mode is what the step tests, and the sync-base step above it
        # refuses a tracked change, so the clone is told to ignore the bit.
        subprocess.run([self.env["REAL_GIT"], "-C", self.row["clone"], "config", "core.fileMode", "false"], check=True)
        marker.chmod(0o644)
        (Path(self.row["clone"]) / ".git/lane-mail/test-1").unlink()
        refused = self.create("--reuse")
        self.assertEqual(refused.returncode, 1, refused.stderr)
        self.assertIn(f"lane-host-ssh: marker-script-missing path={marker} fix=".encode(), refused.stderr)
        self.assertFalse((Path(self.row["clone"]) / ".git/lane-mail/test-1").exists())

    def test_create_names_a_clone_without_the_agent_runtime_setup(self):
        # Every prefix runs the group leader agent-runtime's setup builds, so
        # a clone without that setup refuses before any window opens.
        self.assertEqual(self.create().returncode, 0)
        setup = Path(self.row["clone"]) / ".agents/skills/agent-runtime/scripts/setup"
        subprocess.run([self.env["REAL_GIT"], "-C", self.row["clone"], "config", "core.fileMode", "false"], check=True)
        setup.chmod(0o644)
        refused = self.create("--reuse")
        self.assertEqual((refused.returncode, refused.stdout,
                          f"lane-host-ssh: agent-runtime-setup-missing path={setup} fix=".encode() in refused.stderr),
                         (1, b"", True), refused.stderr)
        original = self.script.read_text()
        step = 'built(row, "agent-runtime", "agent-runtime")'
        self.assertEqual(original.count(step), 1)
        self.script.write_text(original.replace(step, '"agent-runtime"'))
        self.assertEqual(self.create("--reuse").returncode, 0)

    def failed_steps(self, *names):
        """Each way a create or close step fails after the sync-base step's
        output: the recorded cause is the provider's line naming that step's
        own refusal, never that output or a fix= line an earlier step printed.
        Each row plants its failure in a clone of its own, then calls; its
        cause is compared up to the fix= field."""
        clone = lambda: Path(self.row["clone"])
        git = lambda *args: subprocess.run([self.env["REAL_GIT"], "-C", str(clone()), *args], check=True)

        def plant(relative, text):
            # The sync-base step refuses a tracked change, so the clone is
            # told the planted file is unchanged.
            git("update-index", "--skip-worktree", relative)
            (clone() / relative).write_text(text)

        def marker_unrunnable():
            git("config", "core.fileMode", "false")
            (clone() / ".agents/skills/orch/scripts/lane-marker").chmod(0o644)
            return {}

        def setup_refuses():
            # orch's setup prints its readiness, fix= on each unready duty,
            # even when it succeeds, as the real one does.
            orch = ".agents/skills/orch/scripts/setup"
            plant(orch, (clone() / orch).read_text()
                  + "printf 'unready duty=job program=gh cause=absent fix=install gh\\n' >&2\n")
            plant(".agents/skills/agent-runtime/scripts/setup",
                  "#!/bin/sh\nprintf 'error: could not compile `runtime`\\n' >&2\n"
                  "printf 'agent-runtime-setup: build-failed status=101 key=k\\n' >&2\nexit 1\n")
            return {}

        def lane_record():
            (Path(self.row["clone"] + "-worktree") / "tmp").mkdir(exist_ok=True)
            (Path(self.row["clone"] + "-worktree") / "tmp/return.json").write_text("keep")
            return {"ORCH_ARCHIVE_ROOT": "relative"}

        def tar_silent():
            tools = self.root / "silent-tar"
            self.executable(tools / "tar", "#!/usr/bin/env bash\nexit 23\n")
            return {"PATH": f"{tools}{os.pathsep}{self.env['PATH']}"}

        create = lambda **env: self.create("--reuse", **env)
        close = lambda **env: self.call("close", "--item", "TEST-1", **env)
        failed = "lane-host-ssh: remote-failed target=lane.example exit=1 cause="
        rows = (
            ("own-fix", marker_unrunnable, create,
             lambda: f"{failed}lane-host-ssh: marker-script-missing path={clone()}/.agents/skills/orch/scripts/lane-marker"),
            ("setup", setup_refuses, create, lambda: f"{failed}agent-runtime-setup: build-failed status=101 key=k"),
            ("worktree-create", lambda: {"SSH_TEST_WORKTREE_REFUSAL": "create:create-blocked"}, create,
             lambda: f"{failed}worktree-create-blocked: {clone()}"),
            ("worktree-remove", lambda: {"SSH_TEST_WORKTREE_MAIL_KEPT": f"{clone()}/tmp/lane-mail/test-1"}, close,
             lambda: f"{failed}worktree-lane-mail-kept: {clone()}/tmp/lane-mail/test-1"),
            ("archive-root", lane_record, close,
             lambda: "lane-host-ssh: archive-root-failed item=TEST-1 exit=1 "
                     "cause=orch-runtime: setting-invalid key=ORCH_ARCHIVE_ROOT value=relative"),
            ("silent", tar_silent, close, lambda: "lane-host-ssh: remote-failed target=lane.example exit=23 cause=none"),
            # The lock session is each lifecycle verb's first connection.
            ("ssh-refused",
             lambda: {"SSH_TEST_FAIL": "255", "SSH_TEST_FAIL_LINE": "lane@lane.example: Permission denied (publickey)."},
             close, lambda: f"lane-host-ssh: ownership-lock-failed target=lane.example clone={clone()} exit=255 "
                            "cause=lane@lane.example: Permission denied (publickey)."),
        )
        base = self.row["clone"]
        for name, prepare, call, cause in rows:
            if names and name not in names:
                continue
            self.row["clone"] = f"{base}-{name}"
            self.inventory.write_text(json.dumps([self.row]))
            self.assertEqual(self.create().returncode, 0)
            refused = call(**prepare())
            self.assertEqual((refused.returncode != 0, recorded_cause(refused.stderr).partition(b" fix=")[0]),
                             (True, cause().encode()), (name, refused.stderr))

    def test_a_failed_step_s_own_refusal_is_the_recorded_cause(self):
        self.failed_steps()

    def test_control_failed_step_refusals_unrecorded(self):
        """The refusal stays on stderr in each control: one drops the
        provider line's fix=, so the runtime no longer records it, one reads
        the report without the worktree command's Error: mark, and one
        leaves the lock session's stderr uncaptured."""
        original = self.script.read_text()
        controls = (("setup", "    notice(key, **values, cause=refusal, fix=fix)\n",
                     "    notice(key, **values, cause=refusal)\n"),
                    ("worktree-remove", '    re.compile(rb"^(worktree-[a-z0-9-]+: [^\\n]*)\\n  Error: ", re.M),\n', ""),
                    ("ssh-refused", "stdout=subprocess.PIPE, stderr=self.errors,", "stdout=subprocess.PIPE,"))
        for name, rule, mutant in controls:
            self.assertEqual(original.count(rule), 1, rule)
            with self.subTest(row=name), tempfile.TemporaryDirectory() as control:
                self.script = Path(control) / "orch/scripts/lane-host-ssh"
                self.executable(self.script, original.replace(rule, mutant))
                with self.assertRaises(AssertionError):
                    self.failed_steps(name)

    def test_create_names_a_clone_whose_agent_runtime_setup_names_no_binary(self):
        # A setup that answers without a binary leaves the prefix nothing to
        # lead with, so create refuses before any window opens.
        self.assertEqual(self.create().returncode, 0)
        relative = ".agents/skills/agent-runtime/scripts/setup"
        # The sync-base step refuses a tracked change, so the clone is told
        # the planted setup is unchanged.
        subprocess.run([self.env["REAL_GIT"], "-C", self.row["clone"], "update-index", "--skip-worktree", relative],
                       check=True)
        (Path(self.row["clone"]) / relative).write_text("#!/bin/sh\nprintf 'agent-runtime-setup: held\\n'\n")
        refused = self.create("--reuse")
        self.assertEqual((refused.returncode, refused.stdout,
                          b"lane-host-ssh: agent-runtime-unbuilt output=agent-runtime-setup: held fix=" in refused.stderr),
                         (1, b"", True), refused.stderr)

    def test_prefix_names_a_record_it_could_not_write(self):
        # A record that cannot be written ends the prefix there: the harness
        # never starts, and the pane carries the group leader's keyed line.
        created = self.create(harness="codex")
        self.assertEqual(created.returncode, 0, created.stderr)
        prefix = dict(word.split("=", 1) for word in created.stdout.decode().strip().split("\t"))["remote-prefix"]
        record = Path(self.row["clone"]) / ".git/lane-host-pid"
        record.mkdir()
        run = subprocess.run(["bash", "-c", prefix + " " + shlex.quote("printf started")],
                             env={**self.env, "HOME": str(self.root)}, capture_output=True, start_new_session=True)
        self.assertEqual((run.returncode, b"started" in run.stdout,
                          json.loads(run.stdout)["refusal"]["key"],
                          run.stderr.startswith(f"agent-runtime: io-failed operation=read path={record}\n".encode())),
                         (1, False, "io-failed", True), run.stderr)

    @classmethod
    def agent_runtime_binary(cls):
        """The agent-runtime binary setup built for this checkout's sources, found
        through agent-runtime's own key library under the suite's environment."""
        if getattr(cls, "_agent_runtime_binary", None) is None:
            runtime = PACKAGE.parent / "agent-runtime"
            found = subprocess.run(
                ["bash", "-c", 'refuse() { printf "%s\\n" "$*" >&2; exit 1; }; . "$1" && cache=$(agent_runtime_cache) '
                 '&& key=$(agent_runtime_key "$2") && printf "%s/bin/agent-runtime-%s" "$cache" "$key"',
                 "key", str(runtime / "scripts/lib/key.sh"), str(runtime / "runtime")],
                env=cls._runtime_env, capture_output=True, text=True, check=True)
            cls._agent_runtime_binary = Path(found.stdout)
        return cls._agent_runtime_binary

    @classmethod
    def runtime_binary(cls):
        """The orch-runtime binary setup built for this checkout's sources, found
        through agent-runtime's own key library under the suite's environment."""
        if getattr(cls, "_runtime_binary", None) is None:
            found = subprocess.run(
                ["bash", "-c", 'refuse() { printf "%s\\n" "$*" >&2; exit 1; }; . "$1" && cache=$(agent_runtime_cache) '
                 '&& key=$(agent_runtime_key "$2") && printf "%s/bin/orch-runtime-%s" "$cache" "$key"',
                 "key", str(PACKAGE.parent / "agent-runtime/scripts/lib/key.sh"), str(PACKAGE / "runtime")],
                env=cls._runtime_env, capture_output=True, text=True, check=True)
            cls._runtime_binary = Path(found.stdout)
        return cls._runtime_binary

    def hosted_state_launch(self, harness="claude"):
        """Run delegation and recovery through create's actual hosted prefix."""
        # The source checkout carries no built runtime, so the probe runs the
        # round's recovery through the one setup built here.
        runtime = self.runtime_binary()
        self.assertTrue(os.access(runtime, os.X_OK), f"{runtime}: run skills/orch/scripts/setup first")
        scripts = self.source / ".agents/skills/orch/scripts"
        for name in ("git-context", "orch-env"):
            self.copy_file(PACKAGE / "scripts" / name, scripts / name)
        self.copy_tree(PACKAGE.parent / "github/scripts/lib",
                        self.source / ".agents/skills/github/scripts/lib", dirs_exist_ok=True)
        for args in (("config", "gc.auto", "0"), ("config", "maintenance.auto", "false"),
                     ("add", "."), ("-c", "user.name=Test", "-c", "user.email=test@example.org",
                                    "commit", "--allow-empty", "-qm", "state scripts")):
            subprocess.run([self.env["REAL_GIT"], "-C", str(self.source), *args],
                           env=self.git_env, check=True, capture_output=True)
        created = self.create(harness=harness)
        self.assertEqual(created.returncode, 0, created.stderr)
        fields = dict(word.split("=", 1) for word in created.stdout.decode().strip().split("\t"))
        path = Path(fields["path"])
        self.assertTrue(path.is_absolute(), path)
        self.assertFalse((Path(self.row["clone"]) / "tmp").exists())
        probe = self.root / "state-probe.sh"
        probe.write_text('''set -euo pipefail
export PATH="$1:$PATH"
runtime=@RUNTIME@
"$runtime" state init --item TEST-1 --worktree "$PWD" --branch test-1 >/dev/null
"$runtime" state set-git-head --item TEST-1 /pre_delegate_sha --worktree "$PWD" >/dev/null
"$runtime" state new-round-id --item TEST-1 /dev_round_id >/dev/null
round=$("$runtime" state get --item TEST-1 /dev_round_id | jq -er .result.value)
"$runtime" state set-now --item TEST-1 /dev_delegated_at >/dev/null
rc=0
"$runtime" round --text recover --worktree "$PWD" --issue TEST-1 --round-id "$round" || rc=$?
[[ "$rc" -eq 3 ]]
"$runtime" state set-now --item TEST-1 /dev_delegated_at >/dev/null
'''.replace("@RUNTIME@", shlex.quote(str(runtime))))
        bash = shutil.which("bash", path=self.env["PATH"])
        command = "cd " + shlex.quote(str(path)) + " && exec " + shlex.join([bash, str(probe), str(self.bin)])
        run = self.hosted_prefix_run(fields, command)
        return fields, path, run

    def hosted_prefix_run(self, fields, command):
        child_env = {key: self.env[key] for key in
                     ("HOME", "PATH", "REAL_GIT", "REAL_CHMOD", "REAL_PYTHON", "SSH_TEST_LOG", "SSH_TEST_SOURCE")}
        # A control-host directory must not reach the lane in place of its own.
        child_env["ORCH_STATE_DIR"] = str(self.root / "control-state")
        return subprocess.run([shutil.which("bash", path=self.env["PATH"]), "-c",
                               fields["remote-prefix"] + " " + shlex.quote(command)],
                              env=child_env, capture_output=True, timeout=60, start_new_session=True)

    def assert_hosted_state(self, fields, path, run):
        self.assertEqual(run.returncode, 0, run.stderr)
        state_file = item_record(path / "tmp")
        self.assertTrue(state_file.is_file(), state_file)
        state = json.loads(state_file.read_bytes())
        self.assertEqual(state["worktree"], str(path))
        self.assertEqual(state["pre_delegate_sha"], subprocess.run(
            [self.env["REAL_GIT"], "-C", str(path), "rev-parse", "HEAD"],
            env=self.git_env, check=True, capture_output=True).stdout.decode().strip())
        self.assertEqual(state["recovery_round_id"], state["dev_round_id"])
        self.assertIsInstance(state["dev_delegated_at"], int)
        self.assertFalse((Path(self.row["clone"]) / "tmp").exists())
        self.assertFalse((self.root / "control-state").exists())

    def test_hosted_prefix_carries_state_for_each_harness(self):
        caller_home = self.root / "caller-home"
        caller_home.mkdir()
        caller_config = caller_home / ".gitconfig"
        caller_config.write_text("[commit]\n\tgpgsign = true\n[gpg]\n\tprogram = " +
                                 str(caller_home / "missing-signer") + "\n")
        with mock.patch.dict(os.environ, HOME=str(caller_home), GIT_CONFIG_GLOBAL=str(caller_config)):
            for harness in ("claude", "codex", "pi", "copilot"):
                with self.subTest(harness=harness):
                    if harness == "pi":
                        (self.account / "auth.json").write_bytes(PI_AUTH)
                    fields, path, run = self.hosted_state_launch(harness)
                    self.assert_hosted_state(fields, path, run)
                    closed = self.call("close", "--item", "TEST-1")
                    self.assertEqual(closed.returncode, 0, closed.stderr)

    def test_control_prefix_without_state_export_fails_the_state_contract(self):
        original = self.script.read_text()
        export = 'account_env = ["ORCH_STATE_DIR=" + path + "/tmp", *names]'
        self.assertEqual(original.count(export), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(export, 'account_env = [*names]'))
            fields, path, run = self.hosted_state_launch()
            with self.assertRaises(AssertionError):
                self.assert_hosted_state(fields, path, run)
        self.assertTrue(item_record(self.root / "control-state").is_file())
        self.assertFalse(item_record(path / "tmp").exists())

    def hosted_state_read(self, path):
        """The item's state in the lane worktree's tmp, fetched through the provider's cat and read by jq."""
        fetched = self.call("cat", "--item", "TEST-1", str(item_record(path / "tmp")))
        if fetched.returncode != 0:
            return fetched
        scratch = self.root / "state-read"
        scratch.mkdir(exist_ok=True)
        (scratch / "item-state.json").write_bytes(fetched.stdout)
        return subprocess.run(["jq", "-c", ".", str(scratch / "item-state.json")], capture_output=True, timeout=60)

    def test_hosted_state_read_and_archive_keep_the_prefix_state(self):
        fields, path, run = self.hosted_state_launch()
        self.assert_hosted_state(fields, path, run)
        expected = json.loads(item_record(path / "tmp").read_bytes())
        read = self.hosted_state_read(path)
        self.assertEqual(read.returncode, 0, read.stderr)
        self.assertEqual(json.loads(read.stdout), expected)
        closed = self.call("close", "--item", "TEST-1")
        self.assertEqual(closed.returncode, 0, closed.stderr)
        archive = Path(closed.stdout.decode().strip().removeprefix("kept="))
        with tarfile.open(archive) as saved:
            member = str(item_record(path / "tmp")).lstrip("/")
            self.assertEqual(saved.extractfile("lane-host-state").read(), member.encode() + b"\n")
            self.assertEqual(json.loads(saved.extractfile(member).read()), expected)

    def test_control_archive_without_launch_state_records_no_state(self):
        fields, path, run = self.hosted_state_launch()
        self.assert_hosted_state(fields, path, run)
        original = self.script.read_text()
        rule = 'ORCH_STATE_DIR="$2/tmp" "$1$4" state path'
        self.assertEqual(original.count(rule), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(rule, 'ORCH_STATE_DIR="$1/tmp" "$1$4" state path'))
            closed = self.call("close", "--item", "TEST-1")
            self.assertEqual(closed.returncode, 0, closed.stderr)
            archive = Path(closed.stdout.decode().strip().removeprefix("kept="))
            with tarfile.open(archive) as saved:
                self.assertEqual(saved.extractfile("lane-host-state").read(), b"\n")
                member = str(item_record(path / "tmp")).lstrip("/")
                self.assertIsNotNone(saved.extractfile(member))

    def test_control_lane_mail_marker(self):
        original = self.script.read_text()
        fragment = 'exec "$marker" --launch-record "$4" "$2" "$3"'
        self.assertEqual(original.count(fragment), 1)
        self.script.write_text(original.replace(fragment, 'true'))
        self.assertEqual(self.create().returncode, 0)
        self.assertFalse((Path(self.row["clone"]) / ".git/lane-mail/test-1").exists())
        self.assertFalse((self.worktree_root() / "tmp/lane-mail/TEST-1").exists())

    def test_put_never_writes_through_a_planted_staging_link(self):
        # The wrapper plants a link at the staging name a PID would give, then
        # execs the real bash, which keeps that PID for the remote script.
        target = self.root / "lane/tmp/lane-mail/TEST-1/to-lane.jsonl"
        target.parent.mkdir(parents=True)
        outside = self.root / "outside"
        outside.write_text("outside\n")
        wrap = self.root / "wrap"
        self.executable(wrap / "bash", '#!/bin/sh\n[ -z "$SSH_TEST_PLANT" ] || ln -s "$SSH_TEST_PLANT_TARGET" "$SSH_TEST_PLANT.kendex-put.$$" 2>/dev/null\nexec "$REAL_BASH" "$@"\n')
        put = self.call("put", "--item", "TEST-1", str(target), data=b"mail\n", PATH=str(wrap) + os.pathsep + self.env["PATH"],
                        REAL_BASH=shutil.which("bash"), SSH_TEST_PLANT=str(target), SSH_TEST_PLANT_TARGET=str(outside))
        self.assertEqual((put.returncode, outside.read_text(), target.read_bytes()), (0, "outside\n", b"mail\n"), put.stderr)

    def test_create_refuses_a_linked_marker(self):
        self.assertEqual(self.create().returncode, 0)
        marker = Path(self.row["clone"]) / ".git/lane-mail/test-1"
        target = self.root / "marker-target"
        marker.unlink()
        marker.symlink_to(target)
        refused = self.create("--reuse")
        # lane-marker owns the containment and the status: 2 is its refusal,
        # and remote() carries that status out rather than flattening it.
        self.assertEqual(refused.returncode, 2, refused.stderr)
        self.assertIn(f"lane-marker: unsafe={marker}\n".encode(), refused.stderr)
        self.assertNotIn(b"path=", refused.stdout)
        self.assertFalse(target.exists())

    def test_mailbox_paths_refuse_a_linked_component(self):
        box = self.root / "lane/tmp/lane-mail/TEST-1"
        away = self.root / "away"
        away.mkdir()
        (away / "to-lane.jsonl").write_text("elsewhere\n")
        box.parent.mkdir(parents=True)
        box.symlink_to(away)
        target = str(box / "to-lane.jsonl")
        for verb, data in (("cat", b""), ("put", b"new\n")):
            with self.subTest(verb=verb):
                refused = self.call(verb, "--item", "TEST-1", target, data=data)
                self.assertEqual(refused.returncode, 3, refused.stderr)
                self.assertIn(f"lane-host-ssh: mailbox-component path={box}\n".encode(), refused.stderr)
        self.assertEqual((away / "to-lane.jsonl").read_text(), "elsewhere\n")

    def test_mailbox_guard_judges_the_last_mailbox_segment(self):
        box = self.root / "srv/tmp/lane-mail/project/tmp/lane-mail/TEST-1"
        away = self.root / "away-last"
        away.mkdir()
        (away / "to-lane.jsonl").write_text("elsewhere\n")
        box.parent.mkdir(parents=True)
        box.symlink_to(away)
        refused = self.call("cat", "--item", "TEST-1", str(box / "to-lane.jsonl"))
        self.assertEqual(refused.returncode, 3, refused.stderr)
        self.assertIn(f"lane-host-ssh: mailbox-component path={box}\n".encode(), refused.stderr)

    def test_session_rows_use_a_bounded_window_with_absolute_positions(self):
        path = self.root / "lane/tmp/lane-mail/TEST-1/session-rows.jsonl"
        path.parent.mkdir(parents=True)
        limit = 1024 * 1024
        row = b'{"event":"Stop","harness":"claude"}\n'
        count = 2 * (limit // len(row) + 1)
        final = b'{"event":"StopFailure"'
        path.write_bytes(row * count + final)
        remote_bin = self.root / "remote-bin"
        self.executable(remote_bin / "python3", "#!/bin/sh\nexit 127\n")

        def read():
            return self.call("cat", "--item", "TEST-1", "--session-rows", str(path),
                             SSH_TEST_REMOTE_BIN=str(remote_bin))

        result = read()
        self.assertEqual(result.returncode, 0, result.stderr)
        header, tail = result.stdout.split(b"\n", 1)
        skipped, size = map(int, header.split(b"\t"))
        self.assertGreater(skipped, 0)
        self.assertGreaterEqual(limit, size)
        self.assertEqual(size, len(tail))
        self.assertEqual(skipped + tail.count(b"\n"), count)
        self.assertEqual(tail, row * (count - skipped) + final)

        path.write_bytes(row + b"x" * (limit + 1) + b"\n")
        oversized = read()
        self.assertNotIn(oversized.returncode, (0, 2))
        self.assertEqual(oversized.stdout, b"")

        path.unlink()
        missing = read()
        self.assertEqual((missing.returncode, missing.stdout), (2, b""))

    @unittest.skipIf(os.geteuid() == 0, "root can traverse directories without search permission")
    def test_session_rows_refuse_an_unsearchable_item_directory(self):
        path = self.root / "lane/tmp/lane-mail/TEST-1/session-rows.jsonl"
        path.parent.mkdir(parents=True)
        path.write_bytes(b'{"event":"Stop"}\n')
        args = ("cat", "--item", "TEST-1", "--session-rows", str(path))
        path.parent.chmod(0o600)
        try:
            blocked = self.call(*args)
        finally:
            path.parent.chmod(0o700)
        self.assertEqual((blocked.returncode, blocked.stdout), (1, b""), blocked.stderr)
        self.assertIn(b"session-rows-lookup-failed", recorded_cause(blocked.stderr).split())

        path.unlink()
        path.parent.rmdir()
        missing = self.call(*args)
        self.assertEqual((missing.returncode, missing.stdout), (2, b""), missing.stderr)

    def test_session_row_counter_exits_when_the_writer_never_opens_its_pipe(self):
        path = self.root / "lane/tmp/lane-mail/TEST-1/session-rows.jsonl"
        path.parent.mkdir(parents=True)
        path.write_bytes(b'{"event":"Stop"}\n')
        remote_bin = self.root / "remote-bin"
        self.executable(remote_bin / "tee", "#!/bin/sh\nexit 127\n")
        args = [str(self.script), "cat", "--item", "TEST-1", "--session-rows", str(path)]
        with subprocess.Popen(args, cwd=self.root, env={**self.env, "SSH_TEST_REMOTE_BIN": str(remote_bin)},
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              start_new_session=True) as provider:
            try:
                stdout, stderr = provider.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(provider.pid, signal.SIGKILL)
                provider.communicate()
                self.fail("The provider remained blocked after the writer exited")
            self.assertEqual((provider.returncode, stdout), (1, b""), stderr)
            self.assertIn(b"session-rows-transfer-failed exit=127", recorded_cause(stderr))

    def test_fresh_clone_uses_host_github_protocol(self):
        self.assertEqual(self.create(SSH_TEST_GIT_PROTOCOL="ssh").returncode, 0)
        self.assertIn("gh repo clone owner/repo " + self.row["clone"], (self.root / "calls").read_text())

    def test_put_uses_portable_private_permissions(self):
        for path in ("-private", str(self.root / "absolute private")):
            with self.subTest(path=path):
                result = self.call("put", "--item", "TEST-1", "--", path,
                                   data=b"secret\n", SSH_TEST_BSD_CHMOD="1")
                self.assertEqual(result.returncode, 0, result.stderr)
                saved = self.root / path
                self.assertEqual(saved.read_bytes(), b"secret\n")
                self.assertEqual(saved.stat().st_mode & 0o777, 0o600)

    def test_put_keeps_the_target_when_a_transfer_is_cut(self):
        """A put whose stream dies mid-feed leaves the previous bytes standing."""
        target = self.root / "mailbox-file"
        self.assertEqual(self.call("put", "--item", "TEST-1", "--", str(target),
                                   data=b"first answer\n").returncode, 0)
        longer = b"a much longer second answer\n"
        cut = self.call("put", "--item", "TEST-1", "--", str(target), data=longer, SSH_TEST_CUT="5")
        self.assertEqual(cut.returncode, 1, cut.stderr)
        self.assertIn(f"lane-host-ssh: put-short expected={len(longer)} arrived=5 fix=".encode(), cut.stderr)
        self.assertEqual(target.read_bytes(), b"first answer\n")
        self.assertEqual(list(target.parent.glob("mailbox-file.kendex-put.*")), [])
        # put's control: a provider that renames whatever arrived. The staged
        # write and the rename stay, so only the count check is removed.
        original = self.script.read_text()
        fragment = 'if [ "$((arrived + 0))" -ne "$2" ]; then'
        self.assertEqual(original.count(fragment), 1)
        self.script.write_text(original.replace(fragment, 'if false; then'))
        self.call("put", "--item", "TEST-1", "--", str(target),
                  data=b"a much longer second answer\n", SSH_TEST_CUT="5")
        self.assertEqual(target.read_bytes(), b"a muc")
        self.script.write_text(original)

    def install_append_library(self):
        # Append reads the host's installed mailbox package. It needs no lane.
        scripts = Path(self.row["clone"]) / ".agents/skills/mailbox/scripts"
        self.copy_tree(PACKAGE.parent / "mailbox/scripts", scripts)
        return scripts / "lib/mailbox-append.sh"

    def test_append_adds_whole_lines_and_nothing_else(self):
        """Each append adds its line; a fragment is closed and a cut adds nothing."""
        self.install_append_library()
        target = self.root / "lane/tmp/lane-mail/TEST-1/to-lane.jsonl"
        target.parent.mkdir(parents=True)
        for line in (b'{"id":"one"}\n', b'{"id":"two"}\n'):
            with self.subTest(line=line):
                result = self.call("append", "--item", "TEST-1", "--", str(target), data=line)
                self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(target.read_bytes(), b'{"id":"one"}\n{"id":"two"}\n')
        self.assertEqual(target.stat().st_mode & 0o777, 0o600)
        # An item directory the lane has not opened yet is created on the way,
        # and the transfer's own umask is what makes the mailbox private.
        fresh = self.root / "lane/tmp/lane-mail/TEST-9/to-lane.jsonl"
        result = self.call("append", "--item", "TEST-1", "--", str(fresh), data=b'{"id":"fresh"}\n')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(fresh.read_bytes(), b'{"id":"fresh"}\n')
        self.assertEqual(fresh.stat().st_mode & 0o777, 0o600)
        # A fragment an interrupted writer left is closed first, with the
        # mark readers skip it by, so the line after it lands whole instead of
        # glued to it and both lost.
        target.write_bytes(b'{"id":"half"')
        result = self.call("append", "--item", "TEST-1", "--", str(target), data=b'{"id":"whole"}\n')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(target.read_bytes(), b'{"id":"half"\x1etorn\n{"id":"whole"}\n')
        # A stream cut short adds nothing and leaves no staging file behind.
        longer = b'{"id":"a much longer line"}\n'
        cut = self.call("append", "--item", "TEST-1", "--", str(target), data=longer, SSH_TEST_CUT="5")
        self.assertEqual(cut.returncode, 1, cut.stderr)
        self.assertIn(f"lane-host-ssh: append-short expected={len(longer)} arrived=5 fix=".encode(), cut.stderr)
        self.assertEqual(target.read_bytes(), b'{"id":"half"\x1etorn\n{"id":"whole"}\n')
        self.assertEqual(list(target.parent.glob("to-lane.jsonl.kendex-append.*")), [])
        # append's control: without the count check a cut stream lands.
        original = self.script.read_text()
        rule = 'if [ "$((arrived + 0))" -ne "$2" ]; then'
        self.assertEqual(original.count(rule), 1)
        self.script.write_text(original.replace(rule, "if false; then"))
        target.write_bytes(b'{"id":"whole"}\n')
        self.call("append", "--item", "TEST-1", "--", str(target), data=b'{"id":"a much longer line"}\n',
                  SSH_TEST_CUT="5")
        self.assertEqual(target.read_bytes(), b'{"id":"whole"}\n{"id"')
        self.script.write_text(original)

    def test_peer_mail_round_trip_over_ssh(self):
        """Peer notes and asks return to the sender through the receiver's provider."""
        sender, peer = self.root / "control", self.root / "peer checkout's"
        for checkout in (sender, peer):
            subprocess.run([self.env["REAL_GIT"], "clone", "-q", "--local", str(self.source), str(checkout)],
                           env=self.git_env, check=True)
            for args in (("config", "gc.auto", "0"), ("config", "maintenance.auto", "false"), ("remote", "remove", "origin")):
                subprocess.run([self.env["REAL_GIT"], *args], cwd=checkout, env=self.git_env, check=True)
        message = self.root / "message"
        aliases = {sender: "control.example", peer: "peer.example"}
        lanes = [self.row, dict(self.row, item="TEST-2", target="unrelated.example",
                                clone=str(self.root / "unavailable clone"))]

        def route(target, alias=None):
            lanes.reverse()
            row = dict(self.row, item="overseer", target=alias or aliases[target], clone=str(target))
            self.inventory.write_text(json.dumps([*lanes, row]))

        def call(source, *args, target=None):
            mail = source / ".agents/skills/mailbox/scripts/lane-mail"
            env = {**self.env, "ORCH_LANE_HOST": str(self.script), "SSH_TEST_EXPECT_TARGET": aliases.get(target, "")}
            return subprocess.run([str(mail), *args], cwd=source, env=env,
                                  capture_output=True, timeout=15)

        def send(source, target, verb, text, *args, alias=None):
            route(target, alias)
            message.write_text(text + "\n")
            return call(source, "peer", verb, "--host", "--repo", str(target), "--file", str(message), *args, target=target)

        def inbox(checkout):
            return checkout / "tmp/lane-mail/overseer/to-lane.jsonl"

        for checkout in (sender, peer):
            # The real status judge finds a recorded controller with no live pane.
            (checkout / "tmp").mkdir(exist_ok=True)
            (checkout / "tmp/workflow-state-oversee.json").write_text('{"controller":{"window":"@1"}}')
        first = send(sender, peer, "send", "First delivery creates a private inbox")
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual((inbox(peer).parent.stat().st_mode & 0o777, inbox(peer).stat().st_mode & 0o777), (0o700, 0o600))
        inbox(peer).with_name("to-lane.watch").write_text(f"at={int(time.time())} interval=60\n")

        for verb in ("send", "ask"):
            with self.subTest(verb=verb):
                sent = send(sender, peer, verb, f"From control by {verb}")
                self.assertEqual(sent.returncode, 0, sent.stderr)
                self.assertTrue(sent.stderr.startswith(f"lane-mail: no-reader={peer} live=false\n".encode()), sent.stderr)
                if verb == "send":
                    self.assertIn(b"monitor=live\n", sent.stdout)
                envelope = json.loads(inbox(peer).read_text().splitlines()[-1])
                self.assertIn(f"id={envelope['id']}".encode(), sent.stdout)
                self.assertEqual((envelope["text"], envelope["kind"], envelope["from"]),
                                 (f"From control by {verb}", "directive" if verb == "send" else "ask", "overseer:control"))
                reply = send(peer, sender, "send", f"Reply to {verb}", "--re", envelope["id"])
                self.assertEqual(reply.returncode, 0, reply.stderr)
                waited = call(sender, "wait", "--item", "overseer", "--id", envelope["id"], "--timeout", "1")
                self.assertEqual(waited.returncode, 0, waited.stderr)
                self.assertEqual(waited.stdout, f"Reply to {verb}\n".encode())
                answer = json.loads(inbox(sender).read_text().splitlines()[-1])
                self.assertEqual((answer["re"], answer["kind"]), (envelope["id"], "answer"))
                self.assertIn(f"id={answer['id']}".encode(), reply.stdout)
                journal = inbox(peer).with_name("to-overseer.jsonl")
                journal.unlink()
                if verb == "send":
                    numbering = Path(str(inbox(sender)) + ".numbering")
                    numbering.write_text("unreadable numbering record\n")
                    failed_read = call(peer, "peer", "send", "--repo", str(sender), "--file", str(message), "--re", envelope["id"])
                    numbering.unlink()
                    self.assertEqual(failed_read.returncode, 2, failed_read.stderr)
                    self.assertTrue(failed_read.stderr.startswith(b"lane-mail: file-unreadable="), failed_read.stderr)
                    self.assertNotIn(b"lane-mail: duplicate", failed_read.stderr)
                    self.assertFalse(journal.exists())
                retry = send(peer, sender, "send", f"Reply to {verb}", "--re", envelope["id"])
                self.assertEqual(retry.returncode, 2, retry.stderr)
                self.assertTrue(retry.stderr.startswith(f"lane-mail: duplicate id={answer['id']}\n".encode()), retry.stderr)
                self.assertEqual(json.loads(journal.read_text()), answer)
                self.assertEqual(json.loads(inbox(sender).read_text().splitlines()[-1]), answer)

        route(peer)
        first_id = json.loads(inbox(peer).read_text().splitlines()[0])["id"]
        # Compaction stores the dropped prefix separately from the live rows.
        Path(str(inbox(peer)) + ".numbering").write_text(json.dumps({"dropped": 2, "first": first_id, "lines": []}))
        hosted = call(sender, "events", "--item", "overseer", "--root", str(peer), "--host", "--box", "to-lane", target=peer)
        local = call(peer, "events", "--item", "overseer", "--box", "to-lane")
        self.assertEqual((hosted.returncode, hosted.stdout), (0, local.stdout), hosted.stderr)
        self.assertIn(b'"answered":true', hosted.stdout)
        self.assertIn(b'"line":3', hosted.stdout)
        self.assertEqual(self.call("cat", "--item", "overseer", str(peer / "missing")).returncode, 1)
        self.assertEqual(self.call("cat", "--item", "overseer", str(inbox(peer).with_suffix(".missing"))).returncode, 2)
        requested = [{"item": "overseer", "path": str(path)} for path in (peer / "missing", inbox(peer).with_suffix(".missing"))]
        batch = self.call("read-many", data=json.dumps(requested).encode())
        self.assertEqual([row["status"] for row in json.loads(batch.stdout)], [1, 2], batch.stderr)
        before = inbox(peer).read_bytes()
        owner = call(sender, "send", "--item", "overseer", "--root", str(peer), "--host", "--directive", "--file", str(message), target=peer)
        self.assertEqual(owner.returncode, 2, owner.stderr)
        self.assertIn(b"lane-host-ssh: peer-only verb=append item=overseer", owner.stderr)
        self.assertEqual(self.call("put", "--item", "overseer", str(inbox(peer)), data=b"owner").returncode, 1)
        owner_envelope = b'{"id":"forged","at":"2026-01-01T00:00:00Z","from":"owner","kind":"directive","text":"no"}\n'
        forged = self.call("peer-append", "--item", "overseer", "--repo", str(peer), data=owner_envelope)
        self.assertEqual(forged.returncode, 3, forged.stderr)
        self.assertIn(b"lane-mail: peer-envelope=", forged.stdout)
        forged_halt = b'{"id":"forged","at":"2026-01-01T00:00:00Z","from":"overseer:control","kind":"directive","halt":true,"text":"no"}\n'
        halted = self.call("peer-append", "--item", "overseer", "--repo", str(peer), data=forged_halt)
        self.assertEqual(halted.returncode, 3, halted.stderr)
        self.assertIn(b"lane-mail: peer-envelope=", halted.stdout)
        clipped = b'{"id":"cut","at":"2026-01-01T00:00:00Z","from":"overseer:control","kind":"directive","text":"no"}\n'
        cut = self.call("peer-append", "--item", "overseer", "--repo", str(peer), data=clipped,
                        SSH_TEST_CUT=str(len(clipped)))
        self.assertEqual(cut.returncode, 3, cut.stderr)
        self.assertIn(b"lane-mail: peer-envelope=", cut.stdout)
        self.assertEqual(inbox(peer).read_bytes(), before)
        wrong = send(sender, peer, "send", "Wrong host", alias="wrong.example")
        self.assertEqual(wrong.returncode, 2, wrong.stderr)
        self.assertTrue(wrong.stderr.startswith(b"lane-mail: host-peer-transport=overseer verb=peer-append exit=255\n"), wrong.stderr)
        self.assertIn(b"ssh-test: wrong-target=wrong.example", wrong.stderr)
        route(sender)
        mismatch = call(sender, "peer", "send", "--host", "--repo", str(peer), "--file", str(message), target=peer)
        self.assertEqual(mismatch.returncode, 2, mismatch.stderr)
        self.assertIn(b"lane-host-ssh: peer-repo-mismatch", mismatch.stderr)
        self.inventory.write_text(json.dumps(lanes))
        no_route = call(sender, "peer", "send", "--host", "--repo", str(peer), "--file", str(message), target=peer)
        self.assertEqual(no_route.returncode, 2, no_route.stderr)
        self.assertIn(b"lane-host-ssh: item-unconfigured item=overseer", no_route.stderr)
        self.assertEqual(inbox(peer).read_bytes(), before)

        (peer / "tmp/workflow-state-oversee.json").unlink()
        refused = send(sender, peer, "ask", "No controller")
        self.assertEqual((refused.returncode, refused.stdout), (2, b""))
        self.assertTrue(refused.stderr.startswith(f"lane-mail: overseer-absent={peer} ".encode()), refused.stderr)
        self.assertEqual(inbox(peer).read_bytes(), before)

    # A race only ever samples one interleaving. Holding the mailbox's own lock
    # through the same orch_take_lock the library calls settles it instead.
    # The release wait is bounded too, so a case that aborts before releasing
    # the lock leaves no process spinning behind the suite.
    HOLD_LOCK = 'set -euo pipefail\n. "%s/file-lock.sh"\nexec 9>>"%s"\norch_take_lock 9 "%s" 30\n' \
        ': > "%s"\nwaited=0\nwhile [ ! -e "%s" ]; do\n' \
        '  waited=$((waited + 1)); [ "$waited" -lt 1200 ] || exit 1\n  sleep 0.05\ndone'

    def test_append_waits_on_the_lock_the_mailbox_owns(self):
        """A second writer of one mailbox waits for it."""
        library = self.install_append_library().parent
        target = self.root / "lane/tmp/lane-mail/TEST-1/to-lane.jsonl"
        target.parent.mkdir(parents=True)
        taken, release = self.root / "lock-taken", self.root / "lock-release"
        hold = self.HOLD_LOCK % (library, target, target, taken, release)
        holder = subprocess.Popen(["bash", "-c", hold], env=self.env)
        # Bounded, and ended as soon as the holder is: a holder that died
        # before taking the lock would otherwise spin to the CI job's own
        # timeout with nothing saying what was in flight.
        deadline = time.monotonic() + 5
        while not taken.exists():
            self.assertIsNone(holder.poll(), "the lock holder exited without taking the lock")
            self.assertLess(time.monotonic(), deadline, f"the lock holder never wrote {taken}")
            time.sleep(0.05)
        appends = []
        stamp = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        for identity in ("first", "second"):
            append = subprocess.Popen(
                [str(self.script), "append", "--item", "TEST-1", "--", str(target)],
                cwd=self.root, env=self.env, stdin=subprocess.PIPE,
                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            append.stdin.write((json.dumps(dict(id=identity, kind="directive", at=stamp,
                                               **{"from": "owner"}, text="one report")) + "\n").encode())
            append.stdin.close()
            appends.append(append)
        # Both transfers wait behind the holder before either can append.
        time.sleep(2)
        during = len(target.read_bytes().splitlines())
        release.write_bytes(b"")
        reports = [append.stderr.read() for append in appends]
        codes = sorted(append.wait() for append in appends)
        holder.wait()
        rows = [json.loads(line) for line in target.read_bytes().splitlines()]
        self.assertEqual((during, len(rows), codes), (0, 1, [0, 4]))
        self.assertIn(f"duplicate id={rows[0]['id']}\n".encode(), b"".join(reports))
        self.assertEqual(list(target.parent.glob("to-lane.jsonl.kendex-append.*")), [])
        # The provider must pass its staged envelope to the shared guard.
        original = self.script.read_text()
        rule = 'mailbox_append_locked "$1" 30 "" "$staged"'
        self.assertEqual(original.count(rule), 1)
        self.addCleanup(self.script.write_text, original)
        self.script.write_text(original.replace(rule, rule.replace('"$staged"', '""')))
        identity = "second" if rows[0]["id"] == "first" else "first"
        repeated = (json.dumps(dict(id=identity, kind="directive", at=stamp,
                                   **{"from": "owner"}, text="one report")) + "\n").encode()
        result = self.call("append", "--item", "TEST-1", "--", str(target), data=repeated)
        self.assertEqual((result.returncode, len(target.read_bytes().splitlines())), (0, 2))

    def test_append_compares_sender_stamps_on_a_lagging_host(self):
        """Sequential UTC envelopes repeat even when the provider clock lags."""
        library = self.install_append_library()
        original = library.read_text()
        self.addCleanup(library.write_text, original)
        rule = '| ($candidate.at | at_epoch) as $now'
        self.assertEqual(original.count(rule), 1)
        # The control restores the provider's clock without removing the judge.
        mutant = original.replace(rule, '| 1699999999 as $now # ' + rule)
        self.assertNotEqual(mutant, original)
        target = self.root / "lane/tmp/lane-mail/TEST-1/to-lane.jsonl"
        target.parent.mkdir(parents=True)
        envelope = dict(id="first", kind="directive", at="2023-11-14T22:13:20Z",
                        **{"from": "owner"}, text="one report")
        for clock, source, expected in ((1700000000, original, (4, 1)),
                                        (1699999999, original, (4, 1)),
                                        (1699999999, mutant, (0, 2))):
            with self.subTest(clock=clock, control=source == mutant):
                self.executable(self.bin / "date", f"#!/bin/sh\nprintf '%s\\n' {clock}\n")
                library.write_text(source)
                target.write_bytes(b"")
                first = self.call("append", "--item", "TEST-1", "--", str(target),
                                  data=(json.dumps(envelope) + "\n").encode())
                self.assertEqual(first.returncode, 0, first.stderr)
                self.assertEqual(first.stderr, b"")
                self.assertEqual(target.read_bytes(), (json.dumps(envelope) + "\n").encode())
                second = self.call("append", "--item", "TEST-1", "--", str(target),
                                   data=(json.dumps(envelope) + "\n").encode())
                self.assertEqual((second.returncode, len(target.read_bytes().splitlines())), expected,
                                 second.stderr)
                if expected == (4, 1):
                    self.assertEqual(second.stderr, b"duplicate id=first\n")
        # An unconditional compatibility warning breaks the current-library row.
        original = self.script.read_text()
        rule = 'if ! declare -F mailbox_duplicate_id >/dev/null; then'
        self.assertEqual(original.count(rule), 1)
        changed = original.replace(rule, 'if true; then # ' + rule)
        self.assertNotEqual(changed, original)
        self.script.write_text(changed)
        target.write_bytes(b"")
        result = self.call("append", "--item", "TEST-1", "--", str(target), data=(json.dumps(envelope) + "\n").encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        remote_library = Path(self.row["clone"]) / ".agents/skills/mailbox/scripts/lib/mailbox-append.sh"
        self.assertEqual(result.stderr, f"lane-host-ssh: append-library-outdated path={remote_library} repeat-check=skipped\n".encode())

    def test_append_names_its_failure_in_a_word(self):
        """The library's number is decoded where it is printed, not passed on."""
        library = self.install_append_library()
        target = self.root / "lane/tmp/lane-mail/TEST-1/to-lane.jsonl"
        target.parent.mkdir(parents=True)
        original = library.read_text()
        opened = 'exec 9>>"$1" || return 2'
        self.assertEqual(original.count(opened), 1)
        # The write row arranges a real failure: the staging succeeds and the
        # target's own open is what fails, which is that branch with no wait. A
        # directory refusing every open would stop at the staging and never
        # reach the decode. The lock row takes its code from a library copy
        # rather than from a real thirty-second wait on a held mailbox.
        # Fields: the target's mode, the library the clone holds, the word an
        # operator must read, and the number they must not.
        rows = (
            (0o400, original, b"reason=write-failed", b"reason=2"),
            (0o600, original.replace(opened, "return 3"), b"reason=lock-timeout", b"reason=3"),
        )
        for mode, source, word, number in rows:
            with self.subTest(word=word):
                target.write_bytes(b'{"id":"kept"}\n')
                target.chmod(mode)
                library.write_text(source)
                refused = self.call("append", "--item", "TEST-1", "--", str(target),
                                    data=b'{"id":"nowhere"}\n')
                target.chmod(0o600)
                self.assertNotEqual(refused.returncode, 0)
                self.assertIn(b"lane-host-ssh: append-failed", refused.stderr)
                self.assertIn(word, refused.stderr)
                self.assertNotIn(number, refused.stderr)
                self.assertEqual(target.read_bytes(), b'{"id":"kept"}\n')
        library.write_text(original)

    @unittest.skipUnless(os.path.exists("/dev/full") and os.path.isdir("/proc/self/fd"),
                         "needs /dev/full and /proc to aim one write at a full device")
    def test_a_full_disk_leaves_no_staged_file_and_names_the_cause(self):
        """A write refused for lack of space says so and leaves nothing staged."""
        self.install_append_library()
        target = self.root / "lane/tmp/lane-mail/TEST-1/to-lane.jsonl"
        target.parent.mkdir(parents=True)
        # The real cat, its output sent to /dev/full when that output is a file
        # SSH_TEST_FULL matches, so the one write it names meets the kernel's
        # own ENOSPC and cat's own report of it.
        full = self.root / "full-bin"
        self.executable(full / "cat", '''#!/usr/bin/env bash
out=$(readlink -- "/proc/$$/fd/1") || out=
if [[ $# -eq 0 && "$out" == $SSH_TEST_FULL ]]; then exec "$REAL_CAT" >/dev/full; fi
exec "$REAL_CAT" "$@"
''')
        env = dict(PATH=str(full) + os.pathsep + self.env["PATH"], REAL_CAT=shutil.which("cat"))

        def write(verb, where):
            target.write_bytes(b'{"id":"kept"}\n')
            return self.call(verb, "--item", "TEST-1", "--", str(target), data=b'{"id":"lost"}\n',
                             SSH_TEST_FULL=where, **env)

        def staged():
            return sorted(p.name for p in target.parent.glob("to-lane.jsonl.kendex-*"))

        # Fields: the verb, the file whose write the disk refuses: the staging
        # copy each verb makes, or the mailbox the library appends to.
        rows = (("append", "*.kendex-append.*"), ("append", "*/to-lane.jsonl"), ("put", "*.kendex-put.*"))
        for verb, where in rows:
            with self.subTest(verb=verb, where=where):
                refused = write(verb, where)
                self.assertEqual(refused.returncode, 1, refused.stderr)
                self.assertIn(f"lane-host-ssh: {verb}-failed path={target} reason=no-space fix=".encode(),
                              refused.stderr)
                self.assertIn(b"No space left on device", refused.stderr)
                self.assertEqual(target.read_bytes(), b'{"id":"kept"}\n')
                self.assertEqual(staged(), [])

    def test_append_names_a_clone_that_predates_the_verb(self):
        """The control machine and the host's clone update apart."""
        library = self.install_append_library()
        target = self.root / "lane/tmp/lane-mail/TEST-1/to-lane.jsonl"
        target.parent.mkdir(parents=True)
        kept = library.read_bytes()
        library.unlink()
        self.addCleanup(library.write_bytes, kept)
        refused = self.call("append", "--item", "TEST-1", "--", str(target), data=b'{"id":"nowhere"}\n')
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn(f"lane-host-ssh: append-library-missing path={library} fix=".encode(), refused.stderr)
        self.assertFalse(target.exists())
        self.assertEqual(list(target.parent.glob("*.kendex-append.*")), [])

    def test_append_delivers_to_an_old_but_present_library(self):
        """An existing host clone can retain append without the repeat guard."""
        library = self.install_append_library()
        old = library.read_text()
        # Model an outdated library: it accepts surplus arguments without judging them.
        for rule, replacement in (("mailbox_duplicate_id()", "legacy_duplicate_id()"),
                                  ('if [ -n "${4:-}" ]; then', 'if false; then')):
            self.assertEqual(old.count(rule), 1)
            changed = old.replace(rule, replacement)
            self.assertNotEqual(changed, old)
            old = changed
        library.write_text(old)
        target = self.root / "lane/tmp/lane-mail/TEST-1/to-lane.jsonl"
        result = self.call("append", "--item", "TEST-1", "--", str(target), data=b'{"id":"nowhere"}\n')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(target.read_bytes(), b'{"id":"nowhere"}\n')
        remote_library = Path(self.row["clone"]) / ".agents/skills/mailbox/scripts/lib/mailbox-append.sh"
        self.assertEqual(result.stderr, f"lane-host-ssh: append-library-outdated path={remote_library} repeat-check=skipped\n".encode())
        self.assertEqual(list(target.parent.glob("*.kendex-append.*")), [])
        # Restoring the refusal loses delivery to the outdated host clone.
        original = self.script.read_text()
        rule = '"$lib/mailbox-append.sh" >&2\n'
        self.assertEqual(original.count(rule), 1)
        changed = original.replace(rule, rule + '  exit 1\n')
        self.assertNotEqual(changed, original)
        self.script.write_text(changed)
        result = self.call("append", "--item", "TEST-1", "--", str(target), data=b'{"id":"nowhere"}\n')
        self.assertEqual((result.returncode, target.read_bytes()), (1, b'{"id":"nowhere"}\n'))

    def test_read_many_preserves_bytes_and_batches_each_target(self):
        rows = [dict(self.row, item=f"TEST-{n}", target=target, clone=str(self.root / f"clone-{n}"))
                for n, target in ((1, "lane.example"), (2, "other.example"), (3, "lane.example"))]
        self.inventory.write_text(json.dumps(rows))
        contents = {"lane.example": b"\x00\xff\nlast", "other.example": b"other\x00\xfe\n"}
        for target, data in contents.items():
            directory = self.root / target
            directory.mkdir()
            (directory / "binary file").write_bytes(data)
            (directory / "empty").touch()
            (directory / "directory").mkdir()
        calls = self.root / "target-calls"
        self.env.update(SSH_TEST_TARGET_ROOT=str(self.root), SSH_TEST_TARGET_CALLS=str(calls),
                        REAL_BASH=shutil.which("bash"))
        self.executable(self.bin / "ssh", '''#!/usr/bin/env python3
import json, os, pathlib, subprocess, sys
words = sys.argv[1:]
target = words[words.index("--") + 1]
with open(os.environ["SSH_TEST_TARGET_CALLS"], "a") as log:
    log.write(json.dumps(target) + "\\n")
if target == os.environ.get("SSH_TEST_FAILED_TARGET"):
    sys.stderr.buffer.write(b"ssh-test-transport-failure\\n")
    sys.exit(int(os.environ["SSH_TEST_FAIL"]))
sys.exit(subprocess.run([os.environ["REAL_BASH"], "-c", words[-1]],
                       cwd=pathlib.Path(os.environ["SSH_TEST_TARGET_ROOT"]) / target,
                       env={key: os.environ[key] for key in ("HOME", "PATH")}).returncode)
''')
        # Interleave hosts and reuse the same remote paths with different bytes.
        requests = [{"item": row["item"], "path": path}
                    for path in ("binary file", "empty", "absent", "directory") for row in rows]
        requests.insert(1, {"item": "UNCONFIGURED", "path": "binary file"})
        targets = {row["item"]: row["target"] for row in rows}

        def assert_reply(failed_target="", failure=0):
            calls.write_text("")
            result = self.call("read-many", data=json.dumps(requests).encode(),
                               SSH_TEST_FAILED_TARGET=failed_target, SSH_TEST_FAIL=str(failure))
            self.assertEqual(result.returncode, 0, result.stderr)
            reply = json.loads(result.stdout)
            self.assertEqual(len(reply), len(requests))
            for request, response in zip(requests, reply):
                self.assertEqual((response["item"], response["path"]), (request["item"], request["path"]))
                target = targets.get(request["item"])
                if target is None or target == failed_target:
                    self.assertNotIn(response["status"], (0, 2, 69))
                    self.assertEqual(response["data"], "")
                    self.assertTrue(response["error"])
                    if target == failed_target:
                        self.assertIn("ssh-test-transport-failure\n", response["error"])
                    continue
                status, data = {"binary file": (0, contents[target]), "empty": (0, b""),
                                "absent": (2, b""), "directory": (1, b"")}[request["path"]]
                self.assertEqual(response["status"], status)
                self.assertEqual(base64.b64decode(response["data"]), data)
            self.assertCountEqual([json.loads(line) for line in calls.read_text().splitlines()], list(contents))

        for target, failure in (("", 0), ("lane.example", 255), ("other.example", 255),
                                ("lane.example", 2), ("lane.example", 69)):
            with self.subTest(target=target, failure=failure):
                assert_reply(target, failure)
        original = self.script.read_text()
        controls = (
            ('groups.setdefault(row["target"], []).append(request)',
             'groups.setdefault(str(len(groups)), []).append(request)', "", 0),
            ('remote(inventory[group[0]["item"]], script,', 'remote(rows[0], script,', "", 0),
            ('*(r["path"] for r in group),\n                        accept=None',
             '*(r["path"] for r in group),\n                        accept=()', "lane.example", 255),
        )
        for rule, replacement, target, failure in controls:
            with self.subTest(control=rule), tempfile.TemporaryDirectory() as control:
                self.assertEqual(original.count(rule), 1)
                changed = original.replace(rule, replacement)
                self.assertNotEqual(changed, original)
                self.script = Path(control) / "orch/scripts/lane-host-ssh"
                self.executable(self.script, changed)
                with self.assertRaises(AssertionError):
                    assert_reply(target, failure)

    def test_cat_tells_an_absent_path_from_one_it_cannot_read(self):
        """Exit 2 is "not there"; every other read failure keeps its own status."""
        absent = self.call("cat", "--item", "TEST-1", "--", str(self.root / "nothing-here"))
        self.assertEqual(absent.returncode, 2, absent.stderr)
        sealed = self.root / "sealed"
        sealed.write_bytes(b"secret\n")
        sealed.chmod(0o000)
        unreadable = self.call("cat", "--item", "TEST-1", "--", str(sealed))
        sealed.chmod(0o600)
        self.assertNotIn(unreadable.returncode, (0, 2), unreadable.stderr)
        # The control: a cat with no presence test, where a missing path is
        # the same status as one it could not read.
        original = self.script.read_text()
        fragment = 'test -e "$1" || exit 2\\ncat -- "$1"'
        self.assertEqual(original.count(fragment), 1)
        self.script.write_text(original.replace(fragment, 'cat -- "$1"'))
        blind = self.call("cat", "--item", "TEST-1", "--", str(self.root / "nothing-here"))
        self.script.write_text(original)
        self.assertEqual(blind.returncode, 1, blind.stderr)

    def fake_npm(self):
        """An npm that logs its call, its directory, and a project setting it
        should not see, then fills node_modules as ci does; under
        SSH_TEST_NPM_FAIL it leaves node_modules emptied, as a failed ci does,
        and exits with that status."""
        self.executable(self.bin / "npm", '''#!/usr/bin/env bash
set -euo pipefail
printf 'npm %s in %s%s\\n' "$*" "$PWD" "${WORKTREE_SYMLINKS+ project-env}" >> "$SSH_TEST_LOG"
clone=$(git rev-parse --show-toplevel)
for root in "$clone" "$clone-worktree"; do
  for name in .env.local "${SSH_TEST_PRIVATE_RELATIVE:-.env.local}" "${SSH_TEST_SECOND_PRIVATE_RELATIVE:-.env.local}" "${SSH_TEST_TARGET_RELATIVE:-.env.local}" "${SSH_TEST_COPY_RELATIVE:-.env.local}"; do
    if [[ -e "$root/$name" || -L "$root/$name" ]]; then exit 91; fi
  done
done
if [[ -n "${SECRET:-}" ]]; then exit 91; fi
rm -rf node_modules
mkdir node_modules
[[ "${SSH_TEST_NPM_FAIL:-0}" == 0 ]] || exit "$SSH_TEST_NPM_FAIL"
touch node_modules/dep
''')

    def log_since(self, mark):
        return (self.root / "calls").read_text().splitlines()[mark:]

    def install_steps(self):
        """Create through changed and unchanged lockfiles, a create the live
        worktree refuses, and a failed install; yield each step's name, its
        exit status, the installs expected, and the log lines its create
        wrote."""
        self.fake_npm()
        self.seed_source("kendex.settings.toml", '[env]\nWORKTREE_SYMLINKS = ".env.local"\n')
        (self.source / ".env.local").write_text('SECRET=private-fixture\nWORKTREE_SYMLINKS=".env.local ui/node_modules"\n')
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
        install = f"npm ci --no-audit --no-fund in {Path(self.row['clone']) / 'ui'}"
        # Per step: its flags, the lockfile the source commits before it
        # (None keeps the last), its environment, its exit status, and the
        # installs it runs. A create without --reuse meets the live worktree
        # and is refused before it may touch the shared node_modules; the
        # changed lockfile it synced installs at the next create that holds
        # the item. A failed install fails create and records nothing, so the
        # next create installs again.
        steps = (
            ("fresh clone", (), None, {}, 0, [install]),
            ("unchanged lockfile", ("--relaunch",), None, {}, 0, []),
            ("refused create", (), '{"lockfileVersion": 3, "changed": 1}\n', {}, 75, []),
            ("changed lockfile", ("--reuse",), None, {}, 0, [install]),
            ("unchanged again", ("--reuse",), None, {}, 0, []),
            ("failed install", ("--reuse",), '{"lockfileVersion": 3, "changed": 2}\n', {"SSH_TEST_NPM_FAIL": "7"}, 7, [install]),
            ("install after a failure", ("--reuse",), None, {}, 0, [install]),
        )
        for name, flags, lockfile, env, code, installs in steps:
            if lockfile is not None:
                self.seed_source("ui/package-lock.json", lockfile)
            mark = len(self.log_since(0)) if (self.root / "calls").exists() else 0
            result = self.create(*flags, **env)
            self.assertEqual(result.returncode, code, (name, result.stderr))
            clone = Path(self.row["clone"])
            self.assertEqual((clone / ".env.local").read_bytes(), self.expected_private_file())
            if name == "fresh clone":
                (Path(str(clone) + "-worktree") / ".env.local").symlink_to(clone / ".env.local")
            yield name, code, installs, self.log_since(mark)

    def test_create_installs_a_linked_node_modules_once_per_lockfile(self):
        """The clone, the lane's main checkout, installs what a node_modules
        entry links once create holds the item and before the final setup
        pass, without the project's settings, and again only when the
        committed lockfile changes or the last install failed."""
        for name, code, installs, log in self.install_steps():
            with self.subTest(step=name):
                self.assertEqual([line for line in log if line.startswith("npm ")], installs)
                if installs and code == 0:
                    creates = [i for i, line in enumerate(log) if line.startswith("worktree create ")]
                    self.assertLess(log.index(installs[0]), creates[-1])

    def test_control_install_can_read_a_private_env_left_in_the_clone(self):
        original = self.script.read_text()
        fragment = 'if test -e "$path" || test -L "$path"; then'
        self.assertEqual(original.count(fragment), 1)
        # Mutate only a disposable executable outside the worktree.
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, 'if false && { test -e "$path" || test -L "$path"; }; then'))
            self.assertNotEqual(self.script.read_text(), original)
            with self.assertRaises(AssertionError):
                self.test_create_installs_a_linked_node_modules_once_per_lockfile()
            exposed = self.create("--reuse")
            self.assertEqual(exposed.returncode, 91, exposed.stderr)
            self.assertFalse((Path(self.row["clone"]) / "ui/node_modules/.lane-host-install").exists())

    def assert_dependency_entry(self, entry, directory, installs):
        self.fake_npm()
        self.seed_source("kendex.settings.toml", f'[env]\nWORKTREE_SYMLINKS = "{entry}"\n')
        lockfile = directory / "package-lock.json"
        if not (self.source / lockfile).exists():
            self.seed_source(str(lockfile), '{"lockfileVersion": 3}\n')
        self.row["clone"] = str(self.root / entry.replace("/", "-"))
        self.inventory.write_text(json.dumps([self.row]))
        mark = len(self.log_since(0)) if (self.root / "calls").exists() else 0
        result = self.create()
        self.assertEqual(result.returncode, 0, result.stderr)
        clone = Path(self.row["clone"])
        blob = subprocess.check_output([self.env["REAL_GIT"], "-C", str(clone),
                                        "rev-parse", f"HEAD:{lockfile}"], env=self.git_env).strip()
        marker = clone / entry / ".lane-host-install"
        actual = ([line for line in result.stderr.splitlines()
                   if line.startswith(b"lane-host-ssh: dependency-install")],
                  [line for line in self.log_since(mark) if line.startswith("npm ")],
                  marker.read_bytes().strip() if marker.exists() else None)
        expected = ([f"lane-host-ssh: dependency-install path={lockfile}".encode()],
                    [f"npm ci --no-audit --no-fund in {clone / directory}"], blob)
        self.assertEqual(actual, expected if installs else ([], [], None))

    def test_create_normalizes_trailing_slashes_before_matching_node_modules(self):
        rows = (("node_modules/", Path("."), True),
                ("packages/app/node_modules/", Path("packages/app"), True),
                ("node_modules///", Path("."), True),
                ("packages/app/node_modules///", Path("packages/app"), True),
                ("mynode_modules/", Path("."), False))
        for entry, directory, installs in rows:
            with self.subTest(entry=entry):
                self.assert_dependency_entry(entry, directory, installs)

    def test_control_raw_dependency_entry_skips_trailing_slashes(self):
        original = self.script.read_text()
        fragment = 'strip_trailing_slashes "$entry" entry'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, ': ' + fragment))
            self.assertNotEqual(self.script.read_text(), original)
            with self.assertRaises(AssertionError):
                self.assert_dependency_entry("node_modules/", Path("."), True)
            self.assert_dependency_entry("mynode_modules/", Path("."), False)

    def private_install_cases(self, *, exposes=None):
        """Exercise files present in reused clones, including copies made by
        the first worktree setup pass before npm starts."""
        self.fake_npm()
        relative = "config/private file.env"
        second_relative = "config/worktree.env"
        wt = self.source / ".agents/skills/worktree/scripts/worktree"
        original = wt.read_text()
        fragment = '  printf \'%s\\n\' "$path" ;;'
        self.assertEqual(original.count(fragment), 1)
        provisioning = '''  if [[ "${SSH_TEST_PROVISION_PRIVATE:-}" == copy ]]; then
    for name in .env.local "$SSH_TEST_PRIVATE_RELATIVE" "${SSH_TEST_SECOND_PRIVATE_RELATIVE:-.env.local}"; do
      if [[ -f "$PWD/$name" ]]; then
        mkdir -p -- "$(dirname -- "$path/$name")"
        cp -p -- "$PWD/$name" "$path/$name"
      fi
    done
  elif [[ ( "${SSH_TEST_PROVISION_PRIVATE:-}" == relative || "${SSH_TEST_PROVISION_PRIVATE:-}" == alias-copy ) && -f "$PWD/shared.env" ]]; then
    "$PWD/.agents/skills/worktree/scripts/provision" fix-links "$path" >&2
  fi
'''
        self.seed_source(str(wt.relative_to(self.source)), original.replace(fragment, provisioning + fragment))
        # Use the shipped copy and relative-link producer for that table row.
        provision_script = ".agents/skills/worktree/scripts/provision"
        self.executable(self.source / provision_script, (PACKAGE.parent / "worktree/scripts/worktree").read_text())
        self.seed_source(provision_script, (self.source / provision_script).read_text())
        for library in (PACKAGE.parent / "worktree/scripts/lib").glob("*.sh"):
            if library.name not in ("kendex-env.sh", "messages.sh", "links.sh"):
                self.seed_source(f".agents/skills/worktree/scripts/lib/{library.name}", library.read_text())
        self.seed_source(".gitignore", ".env.local\nconfig/\nalias\n.cache/\ntmp/\n")
        rows = (
            ("root settings", "root", "none", 0, False, ""),
            ("nested settings with copies", "nested", "copy", 0, False, ""),
            ("parent selector with copies and failed npm", "parent", "copy", 7, False, ""),
            ("linked private files", "root", "link", 0, False, ""),
            ("private file changes the selector", "root", "copy", 0, True, ""),
            ("different clone and worktree selectors", "divergent", "copy", 0, False, ""),
            ("different selectors with failed npm", "divergent", "copy", 7, False, ""),
            ("shipped copy and relative link", "root", "relative", 0, False, ""),
            ("shipped copy and relative link with failed npm", "root", "relative", 7, False, ""),
            ("named link with a different target", "root", "target-link", 0, False, ""),
            ("shipped copy through a directory alias", "root", "alias-copy", 0, False, "alias/shared.env"),
            ("normalized directory-alias copy", "root", "alias-copy", 0, False, "alias/shared.env/"),
            ("normalized directory-alias copy with failed npm", "root", "alias-copy", 7, False, "alias/shared.env/"),
            ("normalized copy declared only by the retained worktree", "worktree-copies", "alias-copy", 0, False, "alias/shared.env/"),
        )
        for index, (name, selector, provision, status, changes_selector, copy_declaration) in enumerate(rows):
            if exposes is not None and name != exposes:
                continue
            chosen_name = ".env.local" if provision == "relative" else relative
            if provision == "alias-copy":
                chosen_name = "config/private.env"
            settings = f'[env]\nWORKTREE_SYMLINKS = ".env.local ui/node_modules"\nINSTALL_CASE = "{index}"\n'
            if provision == "relative":
                settings = (f'[env]\nWORKTREE_SYMLINKS = "ui/node_modules"\nINSTALL_CASE = "{index}"\n'
                            'WORKTREE_COPIES = "shared.env"\nWORKTREE_RELATIVE_SYMLINKS = ".env.local=shared.env"\n')
            elif provision == "alias-copy":
                settings = (f'[env]\nWORKTREE_SYMLINKS = "ui/node_modules"\nINSTALL_CASE = "{index}"\n'
                            f'WORKTREE_COPIES = ".env.local config/private.env {copy_declaration}"\n')
            selection = f'KENDEX_ENV_FILE = "{chosen_name}"\n'
            self.seed_source("kendex.settings.toml", settings + (selection if selector in ("root", "divergent", "worktree-copies") else ""))
            self.seed_source(".kendex/settings.toml", f'[env]\nINSTALL_CASE = "{index}"\n' + (selection if selector == "nested" else ""))
            self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
            self.row["clone"] = str(self.root / f"private-clone-{index}")
            self.inventory.write_text(json.dumps([self.row]))
            env = {"SSH_TEST_PRIVATE_RELATIVE": chosen_name, "SSH_TEST_PROVISION_PRIVATE": provision}
            if selector == "divergent":
                env["SSH_TEST_SECOND_PRIVATE_RELATIVE"] = second_relative
            if selector == "parent":
                env["SSH_TEST_REMOTE_KENDEX_ENV_FILE"] = relative
            clone, tree = self.seed_hosted_checkout()
            private = clone / ".env.local"
            private.write_bytes(self.expected_private_file())
            private.chmod(0o600)
            # The retained checkout can link the old install before npm runs.
            (clone / "ui/node_modules").mkdir()
            chosen = clone / chosen_name
            chosen.parent.mkdir(exist_ok=True)
            contents = b"SECRET=named-private-fixture\n"
            if provision == "relative":
                contents = self.expected_private_file()
            if changes_selector:
                contents += b"KENDEX_ENV_FILE=config/changed.env\n"
            if provision in ("relative", "target-link", "alias-copy"):
                target = clone / "shared.env"
                target.write_bytes(contents)
                target.chmod(0o600)
                if provision in ("target-link", "alias-copy"):
                    if chosen.exists():
                        chosen.unlink()
                    chosen.symlink_to(os.path.relpath(target, chosen.parent))
                env["SSH_TEST_TARGET_RELATIVE"] = "shared.env"
                if provision == "alias-copy":
                    (clone / "alias").symlink_to(".", target_is_directory=True)
                    env["SSH_TEST_COPY_RELATIVE"] = "alias/shared.env"
                    if selector == "worktree-copies":
                        produced = subprocess.run([shutil.which("bash"), str(clone / provision_script), "fix-links", str(tree)],
                                                  cwd=clone, env=dict(self.env, **env), capture_output=True)
                        self.assertEqual(produced.returncode, 0, produced.stderr)
                        self.assertEqual((tree / "alias/shared.env").read_bytes(), contents)
                        self.seed_source("kendex.settings.toml", settings.replace(copy_declaration, "") + selection)
                if provision == "target-link":
                    shutil.copy2(target, tree / "shared.env")
                    copied = tree / chosen_name
                    copied.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(target, copied)
            else:
                chosen.write_bytes(contents)
                chosen.chmod(0o600)
            private_names = tuple(dict.fromkeys((".env.local", chosen_name)))
            if provision in ("relative", "target-link", "alias-copy"):
                private_names += ("shared.env",)
            if selector == "divergent":
                # The clone advances its settings while the reused tree keeps its selection.
                self.seed_source("kendex.settings.toml", settings + f'KENDEX_ENV_FILE = "{second_relative}"\n')
                private_names += (second_relative,)
                (clone / second_relative).write_bytes(b"SECRET=second-private-fixture\n")
                (clone / second_relative).chmod(0o640)
                for private_name in private_names:
                    target = tree / private_name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(clone / private_name, target)
            if provision == "link":
                for private_name in (".env.local", relative):
                    link = tree / private_name
                    link.parent.mkdir(parents=True, exist_ok=True)
                    link.symlink_to(clone / private_name)
            self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3, "changed": 1}\n')
            if selector in ("divergent", "worktree-copies"):
                # The reused tree keeps its own commit, the changed lockfile in it.
                env["SSH_TEST_TREE_KEEPS"] = "1"
                (tree / "ui/package-lock.json").write_text('{"lockfileVersion": 3, "changed": 1}\n')
                self.git(tree, "commit", "-qam", "item work")
            expected = {private_name: ((clone / private_name).read_bytes(), (clone / private_name).stat().st_mode)
                        for private_name in private_names}
            expected_links = {private_name: os.readlink(clone / private_name)
                              for private_name in private_names if (clone / private_name).is_symlink()}
            mark = len(self.log_since(0)) if (self.root / "calls").exists() else 0
            installed = self.create("--reuse", **env, SSH_TEST_NPM_FAIL=str(status))
            if exposes is not None:
                # fake_npm returns 91 only when it can read a protected input.
                self.assertEqual(installed.returncode, 91, (name, installed.stderr))
                return
            self.assertEqual(installed.returncode, status, (name, installed.stderr))
            calls = [line for line in self.log_since(mark) if line.startswith("npm ")]
            self.assertEqual(calls, [f"npm ci --no-audit --no-fund in {clone / 'ui'}"])
            for private_name in private_names:
                original_file = clone / private_name
                self.assertEqual((original_file.read_bytes(), original_file.stat().st_mode), expected[private_name])
                self.assertEqual(original_file.is_symlink(), private_name in expected_links)
                if private_name in expected_links:
                    self.assertEqual(os.readlink(original_file), expected_links[private_name])
                if provision != "none" and (provision != "target-link" or private_name != ".env.local") and (provision != "alias-copy" or private_name != "shared.env"):
                    restored = tree / private_name
                    self.assertEqual(restored.read_bytes(), original_file.read_bytes())
                    linked = provision == "link" or (provision == "relative" and private_name == chosen_name)
                    self.assertEqual(restored.is_symlink(), linked)
                    if provision == "link":
                        self.assertEqual(os.readlink(restored), str(original_file))
                    elif linked:
                        self.assertEqual(os.readlink(restored), os.path.relpath(tree / "shared.env", restored.parent))
                    else:
                        self.assertEqual(restored.stat().st_mode, original_file.stat().st_mode)
            self.assertEqual(chosen.stat().st_mode & 0o777, 0o600)
            if provision == "alias-copy":
                copied = tree / "alias/shared.env"
                self.assertFalse(copied.is_symlink())
                self.assertEqual(copied.read_bytes(), contents)
                self.assertEqual(copied.stat().st_mode & 0o777, 0o600)
                self.assertEqual(os.readlink(clone / "alias"), ".")
            self.assertEqual((clone / "ui/node_modules/.lane-host-install").exists(), status == 0)
        self.assertIsNone(exposes, "no private-install row matched the control")

    def test_install_hides_selected_private_files_and_worktree_copies(self):
        self.private_install_cases()

    def test_control_install_leaving_selected_targets_exposes_credentials(self):
        original = self.script.read_text()
        fragment = '      target=$(readlink -- "$path") || return 1'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, '      return 0'))
            self.assertNotEqual(self.script.read_text(), original)
            self.private_install_cases(exposes="named link with a different target")

    def test_control_install_leaving_directory_alias_copies_exposes_credentials(self):
        original = self.script.read_text()
        fragment = 'if test "$copy_root/$copy" -ef "$path"; then'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, 'if false; then'))
            self.assertNotEqual(self.script.read_text(), original)
            self.private_install_cases(exposes="shipped copy through a directory alias")

    def test_control_install_using_raw_copy_declarations_exposes_credentials(self):
        original = self.script.read_text()
        fragment = '    copy=$(normalize_worktree_config_path WORKTREE_COPIES "$entry") || exit 1'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, '    copy="$entry"'))
            self.assertNotEqual(self.script.read_text(), original)
            self.private_install_cases(exposes="normalized directory-alias copy")

    def test_install_refuses_unavailable_copy_support_before_project_settings(self):
        support = ".agents/skills/worktree/scripts/lib"
        originals = {name: (self.source / support / name).read_text() for name in ("messages.sh", "links.sh")}
        self.fake_npm()
        self.seed_source("kendex.settings.toml", '[env]\nWORKTREE_SYMLINKS = "ui/node_modules"\nKENDEX_ENV_FILE = "config/private.env"\n')
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
        contents = 'SECRET=copy-support-fixture\ntouch "$SSH_TEST_SUPPORT_MARKER"\n'
        self.seed_source("config/private.env", contents)
        older_links = originals["links.sh"]
        for function in ("strip_trailing_slashes", "normalize_worktree_config_path", "split_worktree_config_words"):
            header = function + "() {"
            self.assertEqual(older_links.count(header), 1)
            start = older_links.index(header)
            end = older_links.index("\n}\n", start) + len("\n}\n")
            block = older_links[start:end]
            self.assertEqual(older_links.count(block), 1)
            older_links = older_links.replace(block, "")
        rows = (("messages.sh", None, "unreadable", ""),
                ("links.sh", None, "unreadable", ""),
                ("links.sh", older_links, "missing-helper", "strip_trailing_slashes"))
        for index, (name, body, cause, helper) in enumerate(rows):
            for restore_name, original in originals.items():
                path = self.source / support / restore_name
                if not path.exists() or path.read_text() != original:
                    self.seed_source(f"{support}/{restore_name}", original)
            if body is None:
                for args in (("rm", "--", f"{support}/{name}"),
                             ("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "remove support")):
                    subprocess.run([self.env["REAL_GIT"], "-C", str(self.source), *args],
                                   env=self.git_env, check=True, capture_output=True)
            else:
                self.seed_source(f"{support}/{name}", body)
            self.row["clone"] = str(self.root / f"unavailable-copy-support-{index}")
            self.inventory.write_text(json.dumps([self.row]))
            marker = self.root / f"copy-settings-loaded-{index}"
            mark = len(self.log_since(0)) if (self.root / "calls").exists() else 0
            inherited = {f"BASH_FUNC_{function}%%": "() { return 0; }"
                         for function in ("strip_trailing_slashes", "normalize_worktree_config_path", "split_worktree_config_words")}
            result = self.create(SSH_TEST_SUPPORT_MARKER=str(marker), **inherited)
            self.last_copy_support_result = result
            self.assertEqual(result.returncode, 1, result.stderr)
            remote_library = Path(self.row["clone"]) / support / name
            fields = refusals(result.stderr, "copy-support-unavailable")
            # The control plane consumes this support diagnostic.
            expected = [b"lane-host-ssh:", b"copy-support-unavailable", *f"path={remote_library}".encode().split(),
                        f"cause={cause}".encode()]
            if helper:
                expected.append(f"helper={helper}".encode())
            self.assertEqual(fields, [expected])
            self.assertFalse(marker.exists())
            self.assertEqual([line for line in self.log_since(mark) if line.startswith("npm ")], [])
            self.assertEqual((Path(self.row["clone"]) / "config/private.env").read_text(), contents)

    def test_control_unavailable_copy_support_loads_project_settings(self):
        original = self.script.read_text()
        fragment = 'load_copy_support || exit 1'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, ':'))
            self.assertNotEqual(self.script.read_text(), original)
            with self.assertRaises(AssertionError):
                self.test_install_refuses_unavailable_copy_support_before_project_settings()
            # The private file's command line is refused once settings load.
            self.assertIn(b"kendex-env: private-env-line", self.last_copy_support_result.stderr)

    def test_install_rejects_invalid_copy_paths_without_installing(self):
        self.fake_npm()
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
        for index, declaration in enumerate(("../outside.env", "./shared.env", "config/*.env")):
            self.seed_source("kendex.settings.toml", f'[env]\nWORKTREE_SYMLINKS = "ui/node_modules"\nWORKTREE_COPIES = "{declaration}"\n')
            self.row["clone"] = str(self.root / f"invalid-copy-path-{index}")
            self.inventory.write_text(json.dumps([self.row]))
            mark = len(self.log_since(0)) if (self.root / "calls").exists() else 0
            result = self.create()
            self.last_invalid_copy_result = result
            self.assertEqual(result.returncode, 1, result.stderr)
            fields = [line for line in result.stderr.splitlines()
                      if line.startswith(b"worktree-config-path-invalid: ")]
            # worktree_message exposes the rejected setting as a stable record.
            self.assertEqual(fields, [f"worktree-config-path-invalid: WORKTREE_COPIES={declaration}".encode()])
            self.assertEqual([line for line in self.log_since(mark) if line.startswith("npm ")], [])
            clone_private = Path(self.row["clone"]) / ".env.local"
            self.assertEqual(clone_private.read_bytes(), self.expected_private_file())

    def test_control_raw_copy_paths_bypass_the_worktree_path_refusal(self):
        original = self.script.read_text()
        fragment = '    copy=$(normalize_worktree_config_path WORKTREE_COPIES "$entry") || exit 1'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, '    copy="$entry"'))
            self.assertNotEqual(self.script.read_text(), original)
            with self.assertRaises(AssertionError):
                self.test_install_rejects_invalid_copy_paths_without_installing()
            self.assertEqual(self.last_invalid_copy_result.returncode, 0)

    def test_install_refuses_private_targets_outside_both_checkouts(self):
        self.fake_npm()
        self.seed_source("kendex.settings.toml", '[env]\nWORKTREE_SYMLINKS = "ui/node_modules"\nKENDEX_ENV_FILE = "config/selected.env"\n')
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
        made = self.create()
        self.assertEqual(made.returncode, 0, made.stderr)
        clone = Path(self.row["clone"])
        outside = self.root / "outside.env"
        outside.write_bytes(b"SECRET=outside-fixture\n")
        outside.chmod(0o600)
        selected = clone / "config/selected.env"
        selected.parent.mkdir()
        # The spelling starts in the clone, but its final directory is outside.
        selected.symlink_to(str(clone / ".." / outside.name))
        mark = len(self.log_since(0))
        result = self.create("--reuse")
        self.assertEqual(result.returncode, 1, result.stderr)
        fields = refusals(result.stderr, "private-protection-unsafe")
        self.assertEqual(fields, [[b"lane-host-ssh:", b"private-protection-unsafe",
                                  f"path={outside}".encode(), b"cause=outside-roots"]])
        self.assertTrue(selected.is_symlink())
        self.assertEqual(outside.read_bytes(), b"SECRET=outside-fixture\n")
        self.assertEqual(outside.stat().st_mode & 0o777, 0o600)
        self.assertEqual([line for line in self.log_since(mark) if line.startswith("npm ")], [])

    def test_control_install_without_containment_moves_an_outside_target(self):
        original = self.script.read_text()
        fragment = 'if test "$contained" != true; then'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, 'if false; then'))
            self.assertNotEqual(self.script.read_text(), original)
            with self.assertRaises(AssertionError):
                self.test_install_refuses_private_targets_outside_both_checkouts()

    def test_install_refuses_unprotectable_default_paths_with_controls(self):
        self.fake_npm()
        self.seed_source("kendex.settings.toml", '[env]\nWORKTREE_SYMLINKS = "ui/node_modules"\nKENDEX_ENV_FILE = "config/selected.env"\n')
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
        made = self.create()
        self.assertEqual(made.returncode, 0, made.stderr)
        tree = Path(self.row["clone"] + "-worktree")
        default = tree / ".env.local"
        original = self.script.read_text()
        # Relative-link provisioning can leave an unresolved link or a cycle.
        # A retained directory cannot be protected as a private settings file.
        rows = (("unresolved-link", "missing.env"), ("link-cycle", ".env.local"), ("not-file", None))
        for cause, target in rows:
            with self.subTest(cause=cause):
                if target is None:
                    default.mkdir()
                else:
                    default.symlink_to(target)
                result = self.create("--reuse")
                self.assertEqual(result.returncode, 1, result.stderr)
                fields = refusals(result.stderr, "private-protection-unsafe")
                refused_path = tree / target if cause == "unresolved-link" else default
                self.assertEqual(fields, [[b"lane-host-ssh:", b"private-protection-unsafe",
                                          *f"path={refused_path}".encode().split(), f"cause={cause}".encode()]])
                start = original.index(f"cause={cause} fix=")
                fragment = original[start:original.index("return 1", start) + len("return 1")]
                self.assertEqual(original.count(fragment), 1)
                with tempfile.TemporaryDirectory() as control:
                    mutant = Path(control) / "orch/scripts/lane-host-ssh"
                    self.executable(mutant, original.replace(fragment, fragment.replace("return 1", "return 0")))
                    self.assertNotEqual(mutant.read_text(), original)
                    script = self.script
                    self.script = mutant
                    try:
                        control_result = self.create("--reuse")
                    finally:
                        self.script = script
                    self.assertEqual(control_result.returncode, 0, control_result.stderr)
                    with self.assertRaises(AssertionError):
                        self.assertEqual(control_result.returncode, 1, control_result.stderr)
                if target is None:
                    default.rmdir()
                else:
                    self.assertEqual(os.readlink(default), target)
                    default.unlink()

    def test_control_install_hiding_only_default_private_names_exposes_the_selected_file(self):
        original = self.script.read_text()
        fragment = 'if test -e "$path" || test -L "$path"; then'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment,
                'if [[ "$path" == */.env.local ]] && { test -e "$path" || test -L "$path"; }; then'))
            self.assertNotEqual(self.script.read_text(), original)
            self.private_install_cases(exposes="root settings")

    def test_control_install_hiding_only_clone_files_exposes_worktree_copies(self):
        original = self.script.read_text()
        fragment = '  roots+=("$tree")'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, ': # ' + fragment.strip()))
            self.assertNotEqual(self.script.read_text(), original)
            self.private_install_cases(exposes="nested settings with copies")

    def test_control_install_ignoring_one_selected_name_exposes_its_clone_copy(self):
        original = self.script.read_text()
        fragment = '  private_names+=("${selected[1]}")'
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, ': # ' + fragment.strip()))
            self.assertNotEqual(self.script.read_text(), original)
            self.private_install_cases(exposes="different clone and worktree selectors")

    def test_install_refuses_a_remote_loader_without_selected_path_output(self):
        loader = self.source / ".agents/skills/worktree/scripts/lib/kendex-env.sh"
        original = loader.read_text()
        capability = '''kendex_project_env_supports() { # CAPABILITY
  [[ "$1" == selected-private-path ]]
}
'''
        output = '''  if [[ -n "$_kendex_out" ]]; then
    printf -v "$_kendex_out" '%s' "$_kendex_private_file"
  fi
'''
        self.assertEqual(original.count(capability), 1)
        self.assertEqual(original.count(output), 1)
        old_loader = original.replace(capability, "").replace(output, "")
        self.fake_npm()
        self.seed_source("kendex.settings.toml", '[env]\nWORKTREE_SYMLINKS = "ui/node_modules"\nKENDEX_ENV_FILE = "config/private.env"\n')
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
        for capability_body, collision in (("", "selected_private=.env.local\n"), ("", ""),
                                           (capability.replace('[[ "$1" == selected-private-path ]]', "return 1"),
                                            "selected_private=.env.local\n")):
            if loader.read_text() != old_loader + capability_body:
                self.seed_source(str(loader.relative_to(self.source)), old_loader + capability_body)
            self.seed_source("config/private.env", collision + 'touch "$SSH_TEST_LOADER_MARKER"\n')
            self.row["clone"] = str(self.root / f"old-loader-{time.time_ns()}")
            self.inventory.write_text(json.dumps([self.row]))
            marker = self.root / "project-settings-loaded"
            result = self.create(SSH_TEST_LOADER_MARKER=str(marker),
                                 **{"BASH_FUNC_kendex_project_env_supports%%": "() { return 0; }"})
            self.assertEqual(result.returncode, 1, result.stderr)
            remote_loader = Path(self.row["clone"]) / loader.relative_to(self.source)
            fields = refusals(result.stderr, "loader-private-path-missing")
            # The control plane consumes this stable capability diagnostic.
            self.assertEqual(fields, [[b"lane-host-ssh:", b"loader-private-path-missing",
                                      *f"path={remote_loader}".encode().split(), b"output=selected-private-path"]])
            self.assertFalse(marker.exists())
            self.assertEqual([line for line in self.log_since(0) if line.startswith("npm ")], [])

    def test_control_missing_loader_output_loses_the_capability_diagnostic(self):
        original = self.script.read_text()
        fragment = '''if ! declare -F kendex_project_env_supports >/dev/null ||
     ! kendex_project_env_supports selected-private-path; then'''
        self.assertEqual(original.count(fragment), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(fragment, 'if false; then'))
            self.assertNotEqual(self.script.read_text(), original)
            with self.assertRaises(AssertionError):
                self.test_install_refuses_a_remote_loader_without_selected_path_output()

    def test_control_install_without_its_lockfile_marker_runs_every_create(self):
        original = self.script.read_text()
        fragment = 'if test "$installed" = "$blob"; then continue; fi'
        self.assertEqual(original.count(fragment), 1)
        self.script.write_text(original.replace(fragment, ""))
        unchanged = {name: log for name, _, _, log in self.install_steps()}["unchanged lockfile"]
        self.assertTrue(any(line.startswith("npm ") for line in unchanged))

    def test_create_installs_nothing_an_entry_does_not_ask_for(self):
        """No node_modules entry, or one with no committed lockfile, runs no
        install; the second names the lockfile it found missing."""
        # Per row: the WORKTREE_SYMLINKS value, and the key line create prints.
        rows = (
            (".env.local", None),
            (".env.local ui/node_modules",
             b"lane-host-ssh: dependency-install-skipped path=ui/package-lock.json cause=no-committed-lockfile"),
        )
        self.fake_npm()
        self.seed_source("package-lock.json", '{"lockfileVersion": 3}\n')
        for n, (links, line) in enumerate(rows):
            with self.subTest(links=links):
                self.seed_source("kendex.settings.toml", f'[env]\nWORKTREE_SYMLINKS = "{links}"\n')
                self.row["clone"] = str(self.root / f"clone-{n}")
                self.inventory.write_text(json.dumps([self.row]))
                result = self.create()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual([call for call in self.log_since(0) if call.startswith("npm ")], [])
                keyed = [entry for entry in result.stderr.splitlines() if entry.startswith(b"lane-host-ssh: dependency-install")]
                self.assertEqual(keyed, [] if line is None else [line])

    def test_relaunch_recreates_missing_worktree(self):
        first = self.create("--relaunch")
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertTrue(Path(self.row["clone"] + "-worktree").exists())
        self.assertEqual(self.call("close", "--item", "TEST-1").returncode, 0)
        self.assertFalse(Path(self.row["clone"] + "-worktree").exists())
        second = self.create("--relaunch")
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(second.stdout, first.stdout)
        self.assertEqual(self.call("close", "--item", "TEST-1").returncode, 0)

    def relaunch_across_a_runtime_change(self, then=None):
        """A first launch, then the base moving the orch runtime's sources,
        then a relaunch, or THEN called with the launch environment, whose
        sync-base carries the clone across that move. The clone runs the real
        orch-runtime wrapper and key library, so its next runtime call runs
        setup unless setup placed a program for the sources the move left; the
        fixture setup places one, keyed the same way, that runs this
        checkout's runtime. Returns the first launch and the second call."""
        self.real_worktree_source(".env.local")
        orch = self.source / ".agents/skills/orch"
        self.copy_file(PACKAGE / "scripts/orch-runtime", orch / "scripts/orch-runtime")
        self.copy_file(PACKAGE.parent / "agent-runtime/scripts/lib/key.sh",
                       self.source / ".agents/skills/agent-runtime/scripts/lib/key.sh")
        for relative, text in (("Cargo.toml", '[package]\nname = "orch-runtime"\n'), ("Cargo.lock", ""),
                               ("src/main.rs", "fn main() {}\n")):
            (orch / "runtime" / relative).parent.mkdir(parents=True, exist_ok=True)
            (orch / "runtime" / relative).write_text(text)
        self.executable(orch / "scripts/setup", f'''#!/usr/bin/env bash
set -euo pipefail
here="$(cd -- "${{BASH_SOURCE[0]%/*}}" && pwd -P)"
refuse() {{ printf 'orch-runtime-setup: %s\\n' "$*" >&2; exit 1; }}
. "$here/../../agent-runtime/scripts/lib/key.sh"
key="$(agent_runtime_key "$here/../runtime")"
bin="$(agent_runtime_cache)/bin"
mkdir -p -- "$bin"
ln -sfn -- {shlex.quote(str(self.runtime_binary()))} "$bin/orch-runtime-$key"
printf 'agent-runtime-setup: key=fixture binary=%s\\n' {shlex.quote(str(self.agent_runtime_binary()))}
printf 'orch-runtime-setup: key=%s binary=%s\\n' "$key" "$bin/orch-runtime-$key"
''')
        self.git(self.source, "add", ".")
        self.git(self.source, "commit", "-qm", "keyed runtime")
        # A host that can build: sync-base then moves across a runtime change
        # and leaves the build to setup. The worktree's live reader is the
        # clone's wrapper, never a runtime the suite itself runs under.
        self.executable(self.bin / "cargo", "#!/bin/sh\nexit 1\n")
        env = {"AGENT_RUNTIME_CACHE": str(self.root / "runtime-cache"), "ORCH_RUNTIME_BINARY": ""}
        first = self.create(**env)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.seed_source(".agents/skills/orch/runtime/src/main.rs", "fn main() { moved() }\n")
        if then is None:
            return first, self.create("--relaunch", **env)
        return first, then(env)

    def close_across_a_runtime_change(self):
        """The first launch and a close in place of the relaunch."""
        return self.relaunch_across_a_runtime_change(lambda env: self.call("close", "--item", "TEST-1", **env))

    def test_relaunch_across_a_runtime_change_reuses_the_tree(self):
        """A relaunch whose update crosses a runtime change reuses the
        item's tree with no setup run by hand. The build order is not
        asserted: the clone's wrapper builds on its first call."""
        first, relaunch = self.relaunch_across_a_runtime_change()
        self.assertEqual(relaunch.returncode, 0, relaunch.stderr)
        self.assertEqual(self.fields(relaunch.stdout)["path"], self.fields(first.stdout)["path"])
        self.assertEqual((Path(self.row["clone"]) / ".agents/skills/orch/runtime/src/main.rs").read_text(),
                         "fn main() { moved() }\n")

    def test_close_across_a_runtime_change_archives_the_tree(self):
        """A close whose update crosses a runtime change archives and removes
        the item's tree with no setup run by hand. The build order is not
        asserted: the clone's wrapper builds on its first call."""
        first, close = self.close_across_a_runtime_change()
        self.assertEqual(close.returncode, 0, close.stderr)
        self.assertFalse(Path(self.fields(first.stdout)["path"]).exists())
        self.assertEqual((Path(self.row["clone"]) / ".agents/skills/orch/runtime/src/main.rs").read_text(),
                         "fn main() { moved() }\n")

    def git(self, path, *args):
        """Git in a fixture checkout, committing as the fixture's author."""
        return subprocess.run([self.env["REAL_GIT"], "-C", str(path), "-c", "user.name=Test",
                               "-c", "user.email=test@example.org", *args],
                              env=self.git_env, check=True, capture_output=True).stdout

    def real_worktree_source(self, symlinks):
        """The source on main with the worktree skill's own scripts and links."""
        self.copy_tree(PACKAGE.parent / "worktree/scripts", self.source / ".agents/skills/worktree/scripts",
                       dirs_exist_ok=True)
        (self.source / "kendex.settings.toml").write_text(
            f'[env]\nWORKTREE_DEFAULT_BRANCH = "main"\nWORKTREE_SYMLINKS = "{symlinks}"\n')
        with (self.source / ".gitignore").open("a") as ignore:
            ignore.write("node_modules/\n")
        for args in (("branch", "-M", "main"), ("add", "."), ("commit", "-qm", "real worktree fixture")):
            self.git(self.source, *args)

    def commit_in_tree(self, path, relative, text):
        (path / relative).write_text(text)
        self.git(path, "add", "--", relative)
        self.git(path, "commit", "-qm", "item work")
        return self.git(path, "rev-parse", "HEAD").decode().strip()

    @staticmethod
    def fields(output):
        return dict(field.split("=", 1) for field in output.decode().strip().split("\t"))

    def relaunch_after_an_added_dependency(self):
        """A first launch at the base's lockfile, then the item's own commit
        adding a dependency to its tree, then a relaunch; returns the tree,
        the item's lockfile and the relaunch's npm calls."""
        self.executable(self.bin / "npm", '''#!/usr/bin/env bash
set -euo pipefail
printf 'npm %s in %s\\n' "$*" "$PWD" >> "$SSH_TEST_LOG"
mkdir -p node_modules
find node_modules -mindepth 1 -delete
cp package-lock.json node_modules/installed-lockfile
''')
        self.real_worktree_source(".env.local ui/node_modules")
        self.seed_source("ui/package.json", '{"name": "ui"}\n')
        self.seed_source("ui/package-lock.json", '{"lockfileVersion": 3}\n')
        first = self.create()
        self.assertEqual(first.returncode, 0, first.stderr)
        path = Path(self.fields(first.stdout)["path"])
        added = '{"lockfileVersion": 3, "packages": {"node_modules/added": {"version": "1.0.0"}}}\n'
        (path / "ui/package.json").write_text('{"name": "ui", "dependencies": {"added": "1.0.0"}}\n')
        self.git(path, "add", "--", "ui/package.json")
        self.commit_in_tree(path, "ui/package-lock.json", added)
        mark = len(self.log_since(0))
        second = self.create("--relaunch")
        self.assertEqual(second.returncode, 0, second.stderr)
        return path, added, [line for line in self.log_since(mark) if line.startswith("npm ")]

    def test_relaunch_installs_the_dependencies_the_items_own_tree_commits(self):
        """A relaunch installs the lockfile the item's tree commits
        at its head, a dependency absent from the base included, into the
        node_modules the tree links; the clone's own pair is put back."""
        path, added, installs = self.relaunch_after_an_added_dependency()
        clone = Path(self.row["clone"])
        self.assertEqual(installs, [f"npm ci --no-audit --no-fund in {clone / 'ui'}"])
        self.assertEqual((path / "ui/node_modules/installed-lockfile").read_text(), added)
        blob = self.git(path, "rev-parse", "HEAD:ui/package-lock.json").decode().strip()
        self.assertEqual((clone / "ui/node_modules/.lane-host-install").read_text().strip(), blob)
        self.assertEqual(self.git(clone, "status", "--porcelain", "--", "ui"), b"")

    def test_control_relaunch_reading_the_base_lockfile_installs_the_base_set(self):
        original = self.script.read_text()
        rule = '  declared="$tree"\n'
        self.assertEqual(original.count(rule), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(rule, ""))
            with self.assertRaises(AssertionError):
                self.test_relaunch_installs_the_dependencies_the_items_own_tree_commits()
            path = Path(self.fields(self.create("--relaunch").stdout)["path"])
            self.assertEqual((path / "ui/node_modules/installed-lockfile").read_text(), '{"lockfileVersion": 3}\n')

    def relaunch_over_a_conflicting_base(self):
        """A first launch, the item's commit to a file, then the base moving
        that file another way, then a relaunch; returns the tree, the item's
        head and the relaunch."""
        self.real_worktree_source(".env.local")
        self.seed_source("shared.txt", "base\n")
        first = self.create()
        self.assertEqual(first.returncode, 0, first.stderr)
        path = Path(self.fields(first.stdout)["path"])
        head = self.commit_in_tree(path, "shared.txt", "item\n")
        (path / "tmp").mkdir(exist_ok=True)
        (path / "tmp/lane-state").write_text("kept\n")
        self.seed_source("shared.txt", "moved base\n")
        return path, head, self.create("--relaunch")

    def test_relaunch_over_a_conflicting_base_keeps_the_items_work(self):
        """A relaunch whose rebase onto the base conflicts keeps the
        item's tree on its own head, its commits and files intact, and answers
        tree=unrebased on its create line."""
        path, head, result = self.relaunch_over_a_conflicting_base()
        self.assertEqual(result.returncode, 0, result.stderr)
        fields = self.fields(result.stdout)
        self.assertEqual((fields["path"], fields["tree"]), (str(path), "unrebased"))
        self.assertEqual(self.git(path, "rev-parse", "HEAD").decode().strip(), head)
        self.assertEqual((path / "shared.txt").read_text(), "item\n")
        self.assertEqual((path / "tmp/lane-state").read_text(), "kept\n")
        self.assertEqual(self.git(path, "status", "--porcelain"), b"")

    def test_control_relaunch_without_the_keep_fails_the_create(self):
        original = self.script.read_text()
        rule = 'REUSE_KEEPING = ["--reuse", "--keep-on-conflict", "--keep-published"]'
        self.assertEqual(original.count(rule), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(rule, 'REUSE_KEEPING = ["--reuse"]'))
            with self.assertRaises(AssertionError):
                self.test_relaunch_over_a_conflicting_base_keeps_the_items_work()
            failed = self.create("--relaunch")
            self.assertEqual((failed.returncode, failed.stdout), (1, b""), failed.stderr)

    def test_relaunch_at_a_clean_published_head_keeps_it_and_close_removes_the_tree(self):
        """A relaunch over a clean tree at the head the lane pushed, after
        the base moved another file, keeps that head with no rebase, so it
        leaves no rebase map, answers no tree=unrebased, and once that head
        lands the close removes the tree. A map there would hold the tree
        past its close."""
        self.real_worktree_source(".env.local")
        first = self.create()
        self.assertEqual(first.returncode, 0, first.stderr)
        path = Path(self.fields(first.stdout)["path"])
        head = self.commit_in_tree(path, "item.txt", "item\n")
        # An identity in the clone, so a rebase there could run to its end
        # and leave its map, rather than stop on a missing committer.
        for key, value in (("user.name", "Test"), ("user.email", "test@example.org")):
            self.git(path, "config", key, value)
        branch = self.git(path, "branch", "--show-current").decode().strip()
        self.git(path, "push", "-q", "origin", f"HEAD:refs/heads/{branch}")
        self.seed_source("base.txt", "moved base\n")
        result = self.create("--relaunch")
        self.assertEqual(result.returncode, 0, result.stderr)
        fields = self.fields(result.stdout)
        self.assertEqual((fields["path"], fields.get("tree")), (str(path), None), result.stderr)
        self.assertEqual(self.git(path, "rev-parse", "HEAD").decode().strip(), head)
        rebase_map = path / self.git(path, "rev-parse", "--git-path", "kendex-rebase-map").decode().strip()
        self.assertFalse(rebase_map.exists())
        # The pushed head lands on the base, as its pull request's merge does.
        self.git(self.source, "merge", "-q", "--no-edit", branch)
        close = self.call("close", "--item", "TEST-1")
        self.assertEqual(close.returncode, 0, close.stderr)
        self.assertFalse(path.exists())

    def relaunch_over_staged_work(self, worktree_script=None):
        """A first launch, the item's commit, a change staged and left
        uncommitted, then the base moving another file, then a relaunch;
        returns the tree, the item's head and the relaunch. worktree_script
        replaces the fixture's worktree command before the first launch."""
        self.real_worktree_source(".env.local")
        if worktree_script is not None:
            self.seed_source(".agents/skills/worktree/scripts/worktree", worktree_script)
        first = self.create()
        self.assertEqual(first.returncode, 0, first.stderr)
        path = Path(self.fields(first.stdout)["path"])
        head = self.commit_in_tree(path, "item.txt", "item\n")
        (path / "staged.txt").write_text("staged\n")
        self.git(path, "add", "--", "staged.txt")
        self.seed_source("base.txt", "moved base\n")
        return path, head, self.create("--relaunch")

    def test_relaunch_over_staged_work_keeps_it_unrebased(self):
        """A relaunch over a tree holding staged uncommitted work on a moved
        base keeps its head and index and answers tree=unrebased, so the lane
        is not read as rebased."""
        path, head, result = self.relaunch_over_staged_work()
        self.assertEqual(result.returncode, 0, result.stderr)
        fields = self.fields(result.stdout)
        self.assertEqual((fields["path"], fields.get("tree")), (str(path), "unrebased"))
        self.assertEqual(self.git(path, "rev-parse", "HEAD").decode().strip(), head)
        self.assertEqual(self.git(path, "diff", "--cached", "--name-only"), b"staged.txt\n")
        self.assertEqual(self.git(path, "show", ":staged.txt"), b"staged\n")

    def test_relaunch_with_a_worktree_program_before_keep_published_keeps_the_items_work(self):
        """A consumer whose committed worktree program predates
        --keep-published relaunches with --reuse --keep-on-conflict, as it
        did before the option: its relaunch over staged work answers
        tree=unrebased rather than failing on an unknown option."""
        source = PACKAGE.parent / "worktree/scripts/worktree"
        original = source.read_text()
        option = "        --keep-published) KEEP_PUBLISHED=true; shift ;;\n"
        self.assertEqual(original.count(option), 1)
        path, head, result = self.relaunch_over_staged_work(original.replace(option, ""))
        self.assertEqual(result.returncode, 0, result.stderr)
        fields = self.fields(result.stdout)
        self.assertEqual((fields["path"], fields.get("tree")), (str(path), "unrebased"))
        self.assertEqual(self.git(path, "rev-parse", "HEAD").decode().strip(), head)

    def test_control_relaunch_over_staged_work_without_the_dirty_keep_reads_rebased(self):
        source = PACKAGE.parent / "worktree/scripts/worktree"
        original = source.read_text()
        rule = 'skipped the rebase." >&2\n        report_reused_worktree\n'
        self.assertEqual(original.count(rule), 1)
        cut = original.replace(rule, 'skipped the rebase." >&2\n        report_created_worktree; exit 0\n')
        _, _, result = self.relaunch_over_staged_work(cut)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("tree", self.fields(result.stdout))

    def test_relaunch_opens_origin_only_landing_branch(self):
        """A cloud handoff pushes its branch before a static host has a tree."""
        scripts = self.source / ".agents/skills/worktree/scripts"
        self.copy_tree(PACKAGE.parent / "worktree/scripts", scripts, dirs_exist_ok=True)
        self.copy_tree(PACKAGE.parent / "github/scripts", self.source / ".agents/skills/github/scripts",
                        dirs_exist_ok=True)
        # The installed helper must admit each GitHub network operation. The
        # Git stub supplies a local transport only after its HTTPS auth config.
        self.executable(self.bin / "git", '''#!/usr/bin/env bash
set -euo pipefail
network=false
credential=false
rewrite=false
for arg in "$@"; do
  case "$arg" in
    fetch|ls-remote) network=true ;;
    'credential.helper=!gh auth git-credential') credential=true ;;
    'url.https://github.com/.insteadOf=git@github.com:') rewrite=true ;;
  esac
done
if [[ "$network" == true ]]; then
  [[ "$credential" == true && "$rewrite" == true ]] || exit 19
  printf 'authenticated-git %s\\n' "$*" >> "$SSH_TEST_LOG"
  exec "$REAL_GIT" -c "url.$SSH_TEST_SOURCE.insteadOf=git@github.com:owner/repo" "$@"
fi
exec "$REAL_GIT" "$@"
''')
        self.executable(self.bin / "gh", '''#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" == auth && "$2" == status ]]; then exit 0; fi
if [[ "$1" == repo && "$2" == view ]]; then printf 'owner/repo\\n'; exit 0; fi
if [[ "$1" == pr && "$2" == list ]]; then exit 0; fi
exit 9
''')
        self.seed_source("kendex.settings.toml", '[env]\nWORKTREE_DEFAULT_BRANCH = "main"\nWORKTREE_SYMLINKS = ".env.local .agents"\n')
        git = [self.env["REAL_GIT"], "-C", str(self.source)]
        for args in (("config", "gc.auto", "0"), ("config", "maintenance.auto", "false"),
                     ("branch", "-M", "main"), ("add", ".agents"),
                     ("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "real worktree fixture"),
                     ("checkout", "-qb", "test-1")):
            subprocess.run([*git, *args], check=True, capture_output=True)
        self.seed_source("cloud-change", "cloud landing\n")
        head = subprocess.run([*git, "rev-parse", "HEAD"], check=True, capture_output=True).stdout
        subprocess.run([*git, "checkout", "-q", "main"], check=True, capture_output=True)
        clone = Path(self.row["clone"])
        subprocess.run([self.env["REAL_GIT"], "clone", "-q", str(self.source), str(clone)],
                       check=True, capture_output=True)
        clone_git = [self.env["REAL_GIT"], "-C", str(clone)]
        for key, value in (("gc.auto", "0"), ("maintenance.auto", "false")):
            subprocess.run([*clone_git, "config", key, value], check=True, capture_output=True)
        subprocess.run([*clone_git, "remote", "set-url", "origin", "git@github.com:owner/repo"],
                       check=True, capture_output=True)
        self.assertEqual(subprocess.run([*clone_git, "show-ref", "--verify", "--quiet", "refs/heads/test-1"],
                                        capture_output=True).returncode, 1)
        self.assertEqual(subprocess.run([*clone_git, "rev-parse", "refs/remotes/origin/test-1"],
                                        check=True, capture_output=True).stdout, head)
        self.assertFalse((clone / ".git/lane-host-item").exists())
        self.assertEqual(subprocess.run([*clone_git, "worktree", "list", "--porcelain"],
                                        check=True, capture_output=True).stdout.count(b"worktree "), 1)

        original = self.script.read_text()
        admission = 'return ["--base", branch] if existing.returncode == 0 else []'
        self.assertEqual(original.count(admission), 1)
        self.script.write_text(original.replace(admission, "return []"))
        self.assertNotEqual(self.script.read_text(), original)
        refused = self.create("--relaunch")
        self.assertEqual((refused.returncode, refused.stdout), (75, b""), refused.stderr)
        self.assertFalse((clone / ".git/lane-host-item").exists())
        self.script.write_text(original)

        probe = '\"$1/.agents/skills/github/scripts/git-https-auth\" -C \"$1\" ls-remote'
        self.assertEqual(original.count(probe), 1)
        self.script.write_text(original.replace(probe, 'git -C "$1" ls-remote'))
        self.assertNotEqual(self.script.read_text(), original)
        unauthenticated = self.create("--relaunch")
        self.assertEqual((unauthenticated.returncode, unauthenticated.stdout), (19, b""),
                         unauthenticated.stderr)
        self.assertFalse((clone / ".git/lane-host-item").exists())
        self.script.write_text(original)

        result = self.create("--relaunch")
        self.assertEqual(result.returncode, 0, result.stderr)
        path = Path(dict(field.split("=", 1) for field in result.stdout.decode().strip().split("\t"))["path"])
        for args, expected in ((("branch", "--show-current"), b"test-1\n"), (("rev-parse", "HEAD"), head)):
            self.assertEqual(subprocess.run([self.env["REAL_GIT"], "-C", str(path), *args],
                                            check=True, capture_output=True).stdout, expected)
        self.assertEqual((path / "cloud-change").read_text(), "cloud landing\n")
        authenticated = [line.split() for line in self.log_since(0) if line.startswith("authenticated-git ")]
        self.assertTrue(any("ls-remote" in words and "--exit-code" in words and "refs/heads/test-1" in words
                            for words in authenticated), authenticated)
        self.assertEqual(subprocess.run([*clone_git, "config", "--get", "remote.origin.url"],
                                        check=True, capture_output=True).stdout, b"git@github.com:owner/repo\n")

    def test_clone_without_committed_render_refuses_create(self):
        """A render script absent from the checkout, or present but not
        committed at HEAD, is named before create makes a worktree."""
        git = [self.env["REAL_GIT"], "-C", str(self.source)]
        commit = ["-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm"]
        render = self.root / "render"
        shutil.copytree(self.source / ".agents", render, symlinks=True)
        # Per rule: the path the source drops, the clones it applies to, and
        # the keyed line and the script it names.
        rules = (
            ("orch/scripts/sync-base", ("new", "existing"), "render-missing", "orch/scripts/sync-base"),
            ("worktree/scripts/worktree", ("new", "existing"), "render-missing", "worktree/scripts/worktree"),
            (None, ("untracked",), "render-untracked", "orch/scripts/sync-base"),
        )
        for dropped, kinds, key, named in rules:
            relative = ".agents/skills/" + dropped if dropped else ".agents"
            subprocess.run([*git, "rm", "-rq", "--", relative], check=True)
            subprocess.run([*git, *commit, "drop " + relative], check=True)
            for kind in kinds:
                with self.subTest(rule=key, named=named, clone=kind):
                    self.row["clone"] = str(self.root / f"{named.split('/')[0]}-{kind}")
                    self.inventory.write_text(json.dumps([self.row]))
                    if kind != "new":
                        subprocess.run([self.env["REAL_GIT"], "clone", "-q", str(self.source), self.row["clone"]], check=True)
                    if kind == "untracked":
                        # What the retired bootstrap's refresh left behind.
                        shutil.copytree(render, Path(self.row["clone"], ".agents"), symlinks=True)
                    result = self.create()
                    self.assertEqual(refusals(result.stderr, key),
                                     [[b"lane-host-ssh:", key.encode(),
                                       *f"path={self.row['clone']}/.agents/skills/{named}".encode().split()]],
                                     result.stderr)
                    self.assertEqual(result.returncode, 1, result.stderr)
                    self.assertFalse(Path(self.row["clone"] + "-worktree").exists())
            subprocess.run([*git, "checkout", "-q", "HEAD~1", "--", relative], check=True)
            subprocess.run([*git, *commit, "restore " + relative], check=True)

    def test_file_lifecycle_and_dirty_close(self):
        self.assertEqual(self.create().returncode, 0)
        path = self.row["clone"] + "-worktree/bytes ' $ file"
        data = b"binary\x00\xff\n"
        Path(path).write_text("old")
        Path(path).chmod(0o644)
        self.assertEqual(self.call("put", "--item", "TEST-1", path, data=data).returncode, 0)
        read = self.call("cat", "--item", "TEST-1", path)
        self.assertEqual((read.returncode, read.stdout), (0, data))
        self.assertEqual(Path(path).stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.call("touch", "--item", "TEST-1").returncode, 0)
        self.assertEqual(self.call("list").stdout, b"owner/repo/TEST-1\thosted\t-\tlane.example\n")
        dirty = self.call("close", "--item", "TEST-1")
        self.assertEqual(dirty.returncode, 3)
        self.assertIn(b"close-refused path=", dirty.stderr)
        self.assertEqual(Path(path).read_bytes(), data)
        Path(path).unlink()
        closed = self.call("close", "--item", "TEST-1")
        # The launch opened this lane's mailbox under the worktree's tmp, so a
        # clean close has records to keep and reports where it put them.
        self.assertEqual(closed.returncode, 0, closed.stderr)
        self.assertTrue(closed.stdout.startswith(b"kept="), closed.stdout)
        self.assertTrue(Path(self.row["clone"]).exists())
        self.assertFalse(Path(self.row["clone"] + "-worktree").exists())
        self.assertEqual(self.call("list").stdout, b"owner/repo/TEST-1\tavailable\t-\tlane.example\n")

    def launch_lane(self, on_term="exit 0", name="codex"):
        """A codex lane started through its create's own prefix, a process named NAME in the worktree.

        The prefix's group leader records itself and becomes the harness, so the
        returned process's pid is the one recorded; it leads the new session
        the start makes, so the group it keeps is its own. The harness waits in
        a builtin read on a FIFO nothing writes, never forking, so the group
        holds the harness alone."""
        created = self.create(harness="codex")
        self.assertEqual(created.returncode, 0, created.stderr)
        prefix = dict(word.split("=", 1) for word in created.stdout.decode().strip().split("\t"))["remote-prefix"]
        shutil.copy2(shutil.which("bash"), self.bin / name)
        (self.bin / name).chmod(0o755)
        idle = self.root / f"{name}-idle"
        os.mkfifo(idle)
        command = (f"cd {shlex.quote(self.row['clone'] + '-worktree')} && exec {shlex.quote(str(self.bin / name))} -c "
                   + shlex.quote(f"exec 3<>{shlex.quote(str(idle))}; trap {shlex.quote(on_term)} TERM; printf 'ready\\n'; "
                                 "while :; do read -r -t 0.1 -u 3 _; done"))
        lane = subprocess.Popen(["bash", "-c", prefix + " " + shlex.quote(command)],
                                env={**self.env, "HOME": str(self.root)}, stdout=subprocess.PIPE, start_new_session=True)
        self.addCleanup(lane.wait, 2)
        self.addCleanup(lambda: lane.poll() is None and lane.kill())
        self.addCleanup(lane.stdout.close)
        self.assertEqual(lane.stdout.readline(), b"ready\n")
        return lane

    @staticmethod
    def gone(pid):
        """Whether no live process holds PID: absent, or exited awaiting its parent."""
        try:
            return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] in ("Z", "X")
        except FileNotFoundError:
            return True

    def until_gone(self, *pids):
        deadline = time.monotonic() + 10
        while not all(self.gone(pid) for pid in pids) and time.monotonic() < deadline:
            time.sleep(0.02)
        return [pid for pid in pids if not self.gone(pid)]

    @unittest.skipUnless(sys.platform.startswith("linux"), "the group reading here uses procfs")
    def test_the_prefix_makes_the_lane_group_on_a_server_that_shares_its_own_and_stop_ends_it_alone(self):
        # The SSH server runs every session's command inside one group of its
        # own, as a server with no terminal to give does: the remote shell is a
        # member of that group and leads none. The stand-in is a shell leading
        # a new session and group, with another session's command beside the
        # one it runs through the planted ssh.
        created = self.create(harness="codex")
        self.assertEqual(created.returncode, 0, created.stderr)
        prefix = dict(word.split("=", 1) for word in created.stdout.decode().strip().split("\t"))["remote-prefix"]
        shutil.copy2(shutil.which("bash"), self.bin / "codex")
        idle = self.root / "codex-idle"
        os.mkfifo(idle)
        pids = self.root / "lane-pids"
        line = (f"cd {shlex.quote(self.row['clone'] + '-worktree')} && exec {shlex.quote(str(self.bin / 'codex'))} -c "
                + shlex.quote(f"sleep 600 >/dev/null 2>&1 & member=$!; (sleep 600 >/dev/null 2>&1 & printf '%s\\n' \"$!\" > {shlex.quote(str(pids))}.orphan); "
                              f"printf '%s %s\\n' \"$$\" \"$member\" > {shlex.quote(str(pids))}; exec 3<>{shlex.quote(str(idle))}; "
                              "while :; do read -r -t 0.1 -u 3 _; done"))
        server = subprocess.Popen(["bash", "-c", 'sleep 600 >/dev/null 2>&1 & printf "%s\\n" "$!"; "$@"; wait', "server",
                                   "ssh", "-t", "-o", "BatchMode=yes", "--", self.row["target"], prefix + " " + shlex.quote(line)],
                                  env={**self.env, "HOME": str(self.root)}, stdout=subprocess.PIPE, start_new_session=True)
        record = Path(self.row["clone"]) / ".git/lane-host-pid"
        # The lane's group by its record, then the server's session, which
        # this row made, by its own group id.
        self.addCleanup(server.wait, 5)
        self.addCleanup(os.killpg, server.pid, signal.SIGKILL)
        self.addCleanup(subprocess.run, [str(self.agent_runtime_binary()), "process", "stop", "--grace-secs", "1",
                                         "--file", str(record)], capture_output=True)
        self.addCleanup(server.stdout.close)
        bystander = int(server.stdout.readline())
        deadline = time.monotonic() + 20
        while not (pids.exists() and pids.read_text().endswith("\n")) and time.monotonic() < deadline:
            time.sleep(0.02)
        leader, member = map(int, pids.read_text().split())
        orphan = int(Path(str(pids) + ".orphan").read_text())
        self.assertEqual(json.loads(record.read_text())["pid"], leader)
        pgrp = int(Path(f"/proc/{leader}/stat").read_text().rsplit(")", 1)[1].split()[2])
        self.assertEqual((pgrp, leader != server.pid), (leader, True))
        status = self.call("status", "--item", "TEST-1", "--harness", "codex")
        self.assertEqual((status.returncode, status.stdout), (0, b"running\n"), status.stderr)
        stopped = self.call("stop", "--item", "TEST-1", "--harness", "codex")
        self.assertEqual((stopped.returncode, stopped.stdout), (0, b"stopped item=TEST-1 processes=3\n"), stopped.stderr)
        self.assertEqual(self.until_gone(leader, member, orphan), [])
        self.assertEqual((server.poll(), self.gone(bystander)), (None, False))
        status = self.call("status", "--item", "TEST-1", "--harness", "codex")
        self.assertEqual((status.returncode, status.stdout), (0, b"exited\n"), status.stderr)

    def on_terminal(self, script):
        """SCRIPT run by bash leading a new session whose controlling terminal
        is a pty: its pid, exit status and everything the terminal showed."""
        pid, master = pty.fork()
        if pid == 0:
            try:
                os.execve(shutil.which("bash"), ["bash", "-c", script], {**self.env, "HOME": str(self.root)})
            finally:
                os._exit(127)
        shown = b""
        while True:
            try:
                chunk = os.read(master, 4096)
            except OSError:
                break
            if not chunk:
                break
            shown += chunk
        os.close(master)
        return pid, os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]), shown

    def test_a_prefix_on_a_terminal_keeps_the_group_it_leads_and_refuses_one_it_does_not(self):
        # A pane's `ssh -t` gives the remote shell a terminal whose session it
        # leads: that group is the lane's, and the terminal's hang-up still
        # reaches it. A process holding the terminal that leads no group would
        # make a background group of it, so it refuses with nothing started.
        created = self.create(harness="codex")
        self.assertEqual(created.returncode, 0, created.stderr)
        prefix = dict(word.split("=", 1) for word in created.stdout.decode().strip().split("\t"))["remote-prefix"]
        record = Path(self.row["clone"]) / ".git/lane-host-pid"
        line = shlex.quote("printf started")
        _, code, shown = self.on_terminal("(" + prefix + " " + line + ")")
        self.assertEqual((code, b"agent-runtime: group-unmade cause=terminal" in shown, b"started" in shown, record.exists()),
                         (1, True, False, False), shown)
        pid, code, shown = self.on_terminal(prefix + " " + line)
        self.assertEqual((code, b"started" in shown, json.loads(record.read_text())["pid"]), (0, True, pid), shown)

    def test_status_reads_the_recorded_group_whatever_the_worktree(self):
        lane = self.launch_lane()
        clone = Path(self.row["clone"])
        record = clone / ".git/lane-host-pid"
        status = lambda **env: self.call("status", "--item", "TEST-1", "--harness", "codex", **env)
        running = status()
        self.assertEqual((running.returncode, running.stdout, lane.poll()), (0, b"running\n", None), running.stderr)
        # merge-pr removes the registered tree before its harness exits.
        worktree = Path(self.row["clone"] + "-worktree")
        if sys.platform.startswith("linux") or sys.platform == "darwin":
            proved = self.call("status", "--item", "TEST-1", "--harness", "codex", "--worktree")
            self.assertEqual((proved.returncode, proved.stdout), (0, f"running\n{worktree}\n".encode()),
                             proved.stderr)
            runtime = clone / ".agents/skills/agent-runtime/scripts/agent-runtime"
            original_runtime = runtime.read_text()
            first_group = shlex.quote(str(self.root / "group-read"))
            self.executable(runtime, "#!/bin/sh\n"
                            f"if [ -f {first_group} ]; then\n"
                            "  printf '%s\\n' '{\"result\":{\"reading\":\"unreadable\",\"cause\":\"proc-unreadable\"}}'\n"
                            "  exit 0\n"
                            f"fi\n: > {first_group}\n"
                            + original_runtime)
            failed = self.call("status", "--item", "TEST-1", "--harness", "codex", "--worktree")
            self.assertNotEqual(failed.returncode, 0)
            self.assertEqual(failed.stdout, b"")
            self.assertIn(b"cause=proc-unreadable", recorded_cause(failed.stderr).split())
            runtime.write_text(original_runtime)
        subprocess.run([self.env["REAL_GIT"], "-C", str(clone), "worktree", "remove", "--force", str(worktree)],
                       check=True, capture_output=True, env=self.env)
        self.assertEqual(status().stdout, b"running\n")
        unproved = self.call("status", "--item", "TEST-1", "--harness", "codex", "--worktree")
        self.assertNotEqual(unproved.returncode, 0)
        self.assertEqual(unproved.stdout, b"")
        original = self.script.read_text()
        rule = '{"live": "running", "gone": "exited"}'
        self.assertEqual(original.count(rule), 1)
        self.script.write_text(original.replace(rule, '{"live": "exited", "gone": "exited"}'))
        self.assertNotEqual(status().stdout, b"running\n")
        self.script.write_text(original)
        text = record.read_text()
        record.write_text("4242 Tue Nov 11 09:00:00 2026\n")
        for env in ({}, {"SSH_TEST_FAIL": "7"}):
            failed = status(**env)
            self.assertEqual((failed.returncode != 0, failed.stdout), (True, b""), (env, failed.stderr))
        self.assertIn(b"lane-host-ssh: status-read-failed item=TEST-1", status().stderr)
        record.write_text(text)
        stopped = self.call("stop", "--item", "TEST-1", "--harness", "codex")
        self.assertEqual((stopped.returncode, stopped.stdout), (0, b"stopped item=TEST-1 processes=1\n"), stopped.stderr)
        lane.wait(timeout=5)
        self.assertEqual(status().stdout, b"exited\n")
        record.unlink()
        self.assertEqual(status().stdout, b"exited\n")

    def test_status_activity_reads_the_bound_account_transcript(self):
        capabilities = self.call("capabilities")
        self.assertEqual(capabilities.returncode, 0, capabilities.stderr)
        self.assertIn(b"status-activity=verb", capabilities.stdout.rstrip(b"\n").split(b"\t"))
        self.launch_lane()
        worktree = Path(self.row["clone"] + "-worktree")
        account = Path(self.row["account"])
        day = account / "sessions/2026/12/18"
        day.mkdir(parents=True)
        lead = day / "rollout-stamp-lead.jsonl"
        child = day / "rollout-stamp-child.jsonl"
        for path, identity, parent, modified in ((lead, "lead", None, 100), (child, "child", "lead", 200)):
            path.write_text(json.dumps({"type": "session_meta", "payload": {
                "id": identity, "cwd": str(worktree), "parent_thread_id": parent,
                "source": {"subagent": {}} if parent else "cli"}}) + "\n")
            os.utime(path, (modified, modified))
        context = worktree / "tmp/lane-mail/TEST-1/context.json"
        context.parent.mkdir(parents=True, exist_ok=True)
        status = lambda harness="codex": self.call("status", "--item", "TEST-1",
                                                    "--harness", harness, "--activity")
        absent = status()
        self.assertEqual((absent.returncode, absent.stdout), (0, b"running\nlast_activity=unknown\n"))
        record = {"harness": "codex", "session_id": "lead", "transcript": str(lead)}
        context.write_text(json.dumps(record))
        known = status()
        self.assertEqual((known.returncode, known.stdout), (0, b"running\nlast_activity=200\n"), known.stderr)
        context.write_text(json.dumps({**record, "transcript": str(child)}))
        for harness in ("codex", "pi", "copilot"):
            unknown = status(harness)
            self.assertEqual((unknown.returncode, unknown.stdout),
                             (0, b"running\nlast_activity=unknown\n"), unknown.stderr)

    def test_status_compares_the_cwd_reported_on_a_nonlinux_target(self):
        self.row["clone"] = str(self.root / r"équipe\lane")
        self.inventory.write_text(json.dumps([self.row]))
        lane = self.launch_lane()
        worktree = self.row["clone"] + "-worktree"
        owned = os.stat(worktree)
        elsewhere = self.root.stat()
        remote_bin = self.root / "remote-bin"
        self.executable(remote_bin / "uname", "#!/bin/sh\nprintf 'Darwin\\n'\n")
        expected = shlex.quote(f"-nP -a -p {lane.pid} -d cwd -F0pfDi")
        process = f"p{lane.pid}"
        device, inode = f"D0x{owned.st_dev:x}", f"i{owned.st_ino}"
        cases = (
            ("matching", process, "fcwd", device, inode, 0, 0),
            ("different directory", process, "fcwd", f"D0x{elsewhere.st_dev:x}", f"i{elsewhere.st_ino}", 0, 0),
            ("different device", process, "fcwd", f"D0x{owned.st_dev ^ 1:x}", inode, 0, 0),
            ("wrong pid", "p1", "fcwd", device, inode, 0, 0),
            ("wrong descriptor", process, "frtd", device, inode, 0, 0),
            ("out of order", process, "fcwd", inode, device, 0, 0),
            ("unreadable cwd", process, "fcwd", device, inode, 1, 0),
            ("unreadable worktree", process, "fcwd", device, inode, 0, 1),
        )
        for label, pid_field, descriptor, dev_field, ino_field, lsof_exit, stat_exit in cases:
            with self.subTest(label=label):
                self.executable(remote_bin / "lsof", "#!/bin/sh\n"
                                f"test \"$*\" = {expected} || exit 2\n"
                                f"printf '%s\\0\\n%s\\0%s\\0%s\\0\\n' {pid_field} {descriptor} {dev_field} {ino_field}\n"
                                f"exit {lsof_exit}\n")
                self.executable(remote_bin / "stat", "#!/bin/sh\n"
                                "test \"$#\" = 4 && test \"$1\" = -Lf && test \"$2\" = '%Xd %Ui' && test \"$3\" = -- && "
                                f"test \"$4\" = {shlex.quote(worktree)} || exit 2\n"
                                f"printf '%s\\n' '{owned.st_dev:x} {owned.st_ino}'\n"
                                f"exit {stat_exit}\n")
                answer = self.call("status", "--item", "TEST-1", "--harness", "codex", "--worktree",
                                   SSH_TEST_REMOTE_BIN=str(remote_bin), LC_ALL="C")
                if label == "matching":
                    self.assertEqual((answer.returncode, answer.stdout), (0, f"running\n{worktree}\n".encode()),
                                     answer.stderr)
                else:
                    self.assertEqual((answer.returncode, answer.stdout), (1, b""), answer.stderr)
                    self.assertIn(b"status-worktree-unconfirmed", recorded_cause(answer.stderr).split())

    def test_stop_reaches_the_recorded_group_alone_whatever_the_worktree(self):
        # merge-pr removes the item's worktree before its lane goes idle: the
        # stop reads no directory. A record whose pid now carries another
        # start names a group that ended, and nothing is signalled by it.
        lane = self.launch_lane()
        record = Path(self.row["clone"]) / ".git/lane-host-pid"
        text = record.read_text()
        record.write_text(json.dumps({"pid": lane.pid, "start": "ticks:1"}))
        reused = self.call("stop", "--item", "TEST-1", "--harness", "codex")
        self.assertEqual((reused.returncode, reused.stdout, lane.poll()),
                         (0, b"stopped item=TEST-1 processes=0\n", None), reused.stderr)
        record.write_text(text)
        worktree = Path(self.row["clone"] + "-worktree")
        subprocess.run([self.env["REAL_GIT"], "-C", self.row["clone"], "worktree", "remove", "--force", str(worktree)],
                       check=True, capture_output=True)
        stopped = self.call("stop", "--item", "TEST-1", "--harness", "codex")
        self.assertEqual((stopped.returncode, stopped.stdout), (0, b"stopped item=TEST-1 processes=1\n"), stopped.stderr)
        self.assertEqual(lane.wait(timeout=5), 0)
        again = self.call("stop", "--item", "TEST-1", "--harness", "codex")
        self.assertEqual((again.returncode, again.stdout), (0, b"stopped item=TEST-1 processes=0\n"), again.stderr)

    def test_stop_and_close_refuse_a_record_they_cannot_read(self):
        self.assertEqual(self.create().returncode, 0)
        record = Path(self.row["clone"]) / ".git/lane-host-pid"
        record.write_text("4242 Tue Nov 11 09:00:00 2026\n")
        refused = self.call("stop", "--item", "TEST-1", "--harness", "claude")
        self.assertEqual((refused.returncode, refused.stdout, b"agent-runtime: record-shape" in refused.stderr,
                          recorded_cause(refused.stderr).startswith(
                              b"lane-host-ssh: stop-failed item=TEST-1 outcome=refused exit=1 cause=agent-runtime: record-shape ")),
                         (1, b"", True, True), refused.stderr)
        original = self.script.read_text()
        for control in (False, True):
            if control:
                guarded = 'stop_lane(row, args.item, "close-stop-failed")'
                self.assertEqual(original.count(guarded), 1)
                self.script.write_text(original.replace(guarded, "try:\n            " + guarded
                                                        + "\n        except SystemExit:\n            pass"))
            closed = self.call("close", "--item", "TEST-1")
            kept = (closed.returncode, b"lane-host-ssh: close-stop-failed item=TEST-1" in closed.stderr,
                    record.exists(), Path(self.row["clone"] + "-worktree").exists())
            if control:
                self.assertNotEqual(kept, (1, True, True, True), closed.stderr)
            else:
                self.assertEqual(kept, (1, True, True, True), closed.stderr)
        self.script.write_text(original)

    def test_close_ends_the_lane_group_before_it_removes_the_record(self):
        # A lane whose SSH session held no terminal gets no hang-up when its
        # window closes: the provider's close is its last stop.
        for control in (False, True):
            with self.subTest(control=control):
                case = type(self)()
                self.addCleanup(case.doCleanups)
                case.setUp()
                if control:
                    original = case.script.read_text()
                    stop = '        stop_lane(row, args.item, "close-stop-failed")\n'
                    self.assertEqual(original.count(stop), 1)
                    case.script.write_text(original.replace(stop, ""))
                lane = case.launch_lane()
                closed = case.call("close", "--item", "TEST-1")
                self.assertEqual(closed.returncode, 0, closed.stderr)
                self.assertFalse((Path(case.row["clone"]) / ".git/lane-host-pid").exists())
                try:
                    lane.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass
                self.assertEqual(lane.poll() is None, control)

    @unittest.skipUnless(sys.platform.startswith("linux"), "the job's start is read in procfs")
    def test_worktree_validation_runs_end_only_at_close(self):
        cases = (
            ("stop", ("--harness", "codex"), None, True, False),
            ("close", (), None, True, True),
            ("close", (), b"close-validations-failed", False, False),
        )
        for verb, options, refusal, lane_ends, tree_removed in cases:
            with self.subTest(verb=verb, refusal=refusal), ExitStack() as fixture:
                case = type(self)()
                fixture.callback(case.doCleanups)
                case.setUp()
                lane = case.launch_lane()
                clone = Path(case.row["clone"])
                worktree = Path(case.row["clone"] + "-worktree")
                run = worktree / "tmp/dev-validate-planted"
                run.mkdir(parents=True)
                (run / "start").write_text("start=1\n")
                # Detached validation uses its own group, separate from the harness.
                job = subprocess.Popen(["sleep", "600"], process_group=0)
                case.addCleanup(job.wait, 5)
                case.addCleanup(lambda: job.poll() is None and job.kill())
                command = {"pid": job.pid}
                if refusal is None:
                    identity = subprocess.run([str(case.agent_runtime_binary()), "process", "identity", str(job.pid)],
                                              check=True, capture_output=True)
                    command["start"] = json.loads(identity.stdout)["result"]["start"]
                (run / "command").write_text(json.dumps(command))

                answer = case.call(verb, "--item", "TEST-1", *options)
                self.assertEqual(answer.returncode, 0 if refusal is None else 1, answer.stderr)
                if lane_ends:
                    self.assertEqual(lane.wait(timeout=5), 0)
                else:
                    self.assertIsNone(lane.poll())
                self.assertEqual(worktree.exists(), not tree_removed)
                self.assertEqual((clone / ".git/lane-host-item").exists(), not tree_removed)
                self.assertEqual((clone / ".git/lane-host-pid").exists(), not tree_removed)
                if tree_removed:
                    job.wait(timeout=5)
                    archive = Path(answer.stdout.decode().strip().removeprefix("kept="))
                    with tarfile.open(archive) as saved:
                        member = str(run / "stop").lstrip("/")
                        self.assertEqual(saved.extractfile(member).read(), b"stop-requested\n")
                else:
                    self.assertIsNone(job.poll())
                    if refusal is None:
                        self.assertEqual(answer.stdout, b"stopped item=TEST-1 processes=1\n")
                        self.assertFalse((run / "stop").exists())
                    else:
                        self.assertEqual(answer.stdout, b"")
                        self.assertEqual(recorded_cause(answer.stderr).split()[1:2], [refusal], answer.stderr)

    def test_close_preserves_and_restores_only_traced_render_drift(self):
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        generated = clone / ".agents/skills/orch/scripts/lane-marker"
        original = generated.read_text()
        generated.write_text(original + "# rendered drift\n")
        (clone / ".kendex-generated.json").write_text('[\n  ".agents/skills/orch/scripts/lane-marker",\n  ".agents/skills/orch/scripts/new-render"\n]\n')
        untracked = clone / ".agents/skills/orch/scripts/new-render"
        untracked.write_text("new rendered file\n")
        owned = json.dumps([".agents/skills/orch/scripts/lane-marker",
                            ".agents/skills/orch/scripts/new-render", ".kendex-generated.json"])
        closed = self.call("close", "--item", "TEST-1", SSH_TEST_GENERATED_PATHS=owned)
        self.assertEqual(closed.returncode, 0, closed.stderr)
        self.assertEqual(generated.read_text(), original)
        self.assertFalse(untracked.exists())
        archive = Path(closed.stdout.decode().strip().removeprefix("kept="))
        with tarfile.open(archive) as saved:
            patches = [name for name in saved.getnames() if "/tmp/render-drift-TEST-1-clone-" in name]
            self.assertEqual(len(patches), 1)
            patch = saved.extractfile(patches[0]).read()
            self.assertIn(b"rendered drift", patch)
            self.assertIn(b"new rendered file", patch)

        self.assertEqual(self.create().returncode, 0)
        private = Path(self.row["clone"]) / "private.txt"
        private.write_text("keep\n")
        refused = self.call("close", "--item", "TEST-1")
        self.assertEqual(refused.returncode, 3)
        self.assertIn(b"close-refused path=", refused.stderr)
        self.assertTrue(private.exists())

    def test_close_refuses_shared_settings_and_restores_removed_renders(self):
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        settings = clone / ".claude/settings.json"
        settings.parent.mkdir(exist_ok=True)
        settings.write_text('{"person":true}\n')
        with (clone / ".kendex-generated.json").open("w") as inventory:
            json.dump([".agents/skills/orch/scripts/lane-marker", ".claude/settings.json"], inventory)
        refused = self.call("close", "--item", "TEST-1",
                            SSH_TEST_GENERATED_PATHS='[".kendex-generated.json"]')
        self.assertEqual(refused.returncode, 3, refused.stderr)
        self.assertEqual(settings.read_text(), '{"person":true}\n')

        settings.unlink()
        subprocess.run([self.env["REAL_GIT"], "-C", str(clone), "restore", ".kendex-generated.json"], check=True)
        removed = clone / ".agents/skills/orch/scripts/lane-marker"
        removed.unlink()
        closed = self.call("close", "--item", "TEST-1",
                           SSH_TEST_GENERATED_PATHS='[".agents/skills/orch/scripts/lane-marker"]')
        self.assertEqual(closed.returncode, 0, closed.stderr)
        self.assertTrue(removed.exists())

    def test_close_archive_names_the_runtime_state_path(self):
        state_dir = self.root / "runtime-state"
        record = plant_record(state_dir, '{"cycles": 4}')
        runtime = shlex.quote(str(self.runtime_binary()))
        self.seed_source(".agents/skills/orch/scripts/orch-runtime", f'''#!/bin/sh
if [ "$1 $2" = "state path" ]; then
  exec {runtime} --state-dir {shlex.quote(str(state_dir))} "$@"
fi
exec {runtime} "$@"
''')
        self.assertEqual(self.create().returncode, 0)
        worktree = Path(self.row["clone"] + "-worktree")
        plant_record(worktree / "tmp", '{"cycles": 9}')
        closed = self.call("close", "--item", "TEST-1")
        self.assertEqual(closed.returncode, 0, closed.stderr)
        archive = Path(closed.stdout.decode().strip().removeprefix("kept="))
        with tarfile.open(archive) as saved:
            member = saved.extractfile("lane-host-state").read().decode().rstrip("\n")
            self.assertEqual(member, str(record).lstrip("/"))
            self.assertEqual(saved.extractfile(member).read(), b'{"cycles": 4}')

    def test_close_stops_when_the_state_directory_does_not_resolve(self):
        # A checkout whose settings the loader refuses leaves the item's state
        # unplaced: close stops before anything goes, rather than archive
        # without it. A private env file that is no regular file is refused.
        # With the worktree standing, the clone's runtime cannot read the
        # worktree's validation runs under those settings and refuses first;
        # with it removed there is no run to stop, and the state read refuses.
        created = self.create()
        self.assertEqual(created.returncode, 0, created.stderr)
        path = Path(dict(field.split("=", 1) for field in created.stdout.decode().strip().split("\t"))["path"])
        (path / ".env.local").mkdir()
        closed = self.call("close", "--item", "TEST-1")
        self.assertEqual((closed.returncode, closed.stdout, path.is_dir(),
                          recorded_cause(closed.stderr).startswith(
                              b"lane-host-ssh: close-validations-failed item=TEST-1 exit=2 cause=validate: settings-invalid "),
                          b"settings-invalid" in closed.stderr), (1, b"", True, True, True), closed.stderr)
        subprocess.run([self.env["REAL_GIT"], "-C", self.row["clone"], "worktree", "remove", "--force", str(path)],
                       check=True, capture_output=True)
        clone_env = Path(self.row["clone"]) / ".env.local"
        clone_env.unlink()
        clone_env.mkdir()
        closed = self.call("close", "--item", "TEST-1")
        self.assertNotEqual(closed.returncode, 0, closed.stderr)
        self.assertIn(b"lane-host-ssh: state-unresolved item=TEST-1 fix=", closed.stderr)
        self.assertEqual((closed.stdout, clone_env.is_dir(), (Path(self.row["clone"]) / ".git/lane-host-item").exists()),
                         (b"", True, True))

    def test_close_refuses_a_drift_patch_that_does_not_carry_the_path(self):
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        generated = clone / ".agents/skills/orch/scripts/lane-marker"
        drifted = generated.read_text() + "# preserve first\n"
        generated.write_text(drifted)
        owned = '[".agents/skills/orch/scripts/lane-marker"]'
        closed = self.call("close", "--item", "TEST-1", SSH_TEST_GENERATED_PATHS=owned)
        self.assertEqual(closed.returncode, 0, closed.stderr)
        archive = Path(closed.stdout.decode().strip().removeprefix("kept="))
        with tarfile.open(archive) as saved:
            patches = [name for name in saved.getnames() if "/tmp/render-drift-TEST-1-clone-" in name]
            self.assertEqual(len(patches), 1)
            self.assertIn(b"preserve first", saved.extractfile(patches[0]).read())

    def test_close_saves_an_untracked_render_link_to_a_directory(self):
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        target = self.root / "rendered-skill"
        (target / "nested").mkdir(parents=True)
        link = clone / ".claude/skills/rendered"
        link.parent.mkdir(parents=True, exist_ok=True)
        link.symlink_to(target)
        owned = json.dumps([".claude/skills/rendered"])
        closed = self.call("close", "--item", "TEST-1", SSH_TEST_GENERATED_PATHS=owned)
        self.assertEqual(closed.returncode, 0, closed.stderr)
        self.assertFalse(link.is_symlink())
        archive = Path(closed.stdout.decode().strip().removeprefix("kept="))
        with tarfile.open(archive) as saved:
            patches = [name for name in saved.getnames() if "/tmp/render-drift-TEST-1-clone-" in name]
            self.assertEqual(len(patches), 1)
            patch = saved.extractfile(patches[0]).read()
        self.assertIn(b"new file mode 120000", patch)
        self.assertIn(str(target).encode(), patch)

    def test_close_refuses_when_the_patch_drops_one_of_several_paths(self):
        # The accented name is the fixture for core.quotePath=false as well:
        # apply --numstat prints the C-quoted spelling without it, which never
        # equals the raw path the carry comparison holds.
        render = ".agents/skills/orch/scripts/caf\u00e9-render"
        self.seed_source(render, "rendered\n")
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        marker = clone / ".agents/skills/orch/scripts/lane-marker"
        accented = clone / render
        owned = json.dumps([".agents/skills/orch/scripts/lane-marker", render])
        marker_drift = marker.read_text() + "# marker drift\n"
        accented_drift = accented.read_text(encoding="utf-8") + "# accented drift\n"

        def drift():
            marker.write_text(marker_drift)
            accented.write_text(accented_drift, encoding="utf-8")

        drift()
        closed = self.call("close", "--item", "TEST-1", SSH_TEST_GENERATED_PATHS=owned)
        self.assertEqual(closed.returncode, 0, closed.stderr)
        self.assertNotEqual(marker.read_text(), marker_drift)
        self.assertNotEqual(accented.read_text(encoding="utf-8"), accented_drift)

    @unittest.skipIf(os.geteuid() == 0, "mode 000 does not stop root from reading the file")
    def test_close_refuses_an_untracked_render_the_index_cannot_read(self):
        # No production edit reddens this case on its own: a render git add
        # cannot index leaves the patch without that path, so deleting the
        # add refusal only moves the exit 3 down to the carry comparison. The
        # case holds the contract, that close refuses and keeps both files.
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        marker = clone / ".agents/skills/orch/scripts/lane-marker"
        drifted = marker.read_text() + "# marker drift\n"
        marker.write_text(drifted)
        unreadable = clone / ".agents/skills/orch/scripts/new-render"
        unreadable.write_text("new rendered file\n")
        self.addCleanup(unreadable.chmod, 0o644)
        unreadable.chmod(0o000)
        owned = json.dumps([".agents/skills/orch/scripts/lane-marker",
                            ".agents/skills/orch/scripts/new-render"])
        refused = self.call("close", "--item", "TEST-1", SSH_TEST_GENERATED_PATHS=owned)
        self.assertEqual((refused.returncode, b"close-refused path=" in refused.stderr),
                         (3, True), refused.stderr)
        self.assertTrue(unreadable.exists())
        self.assertEqual(marker.read_text(), drifted)

    def test_close_refuses_when_generated_path_ownership_cannot_be_read(self):
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        generated = clone / ".agents/skills/orch/scripts/lane-marker"
        changed = generated.read_text() + "# keep on owner failure\n"
        generated.write_text(changed)
        refused = self.call("close", "--item", "TEST-1", SSH_TEST_GENERATED_PATHS_STATUS="127")
        self.assertEqual(refused.returncode, 1, refused.stderr)
        self.assertEqual(generated.read_text(), changed)

    def test_forced_host_tty_preserves_binary_reads_and_archive(self):
        self.assertEqual(self.create().returncode, 0)
        path = Path(self.row["clone"] + "-worktree/tmp/binary.dat")
        data = b"record\x00\xff\nnext\n"
        self.assertEqual(self.call("put", "--item", "TEST-1", str(path), data=data,
                                   SSH_TEST_REQUEST_TTY="force").returncode, 0)
        read = self.call("cat", "--item", "TEST-1", str(path), SSH_TEST_REQUEST_TTY="force")
        self.assertEqual((read.returncode, read.stdout), (0, data))
        closed = self.call("close", "--item", "TEST-1", SSH_TEST_REQUEST_TTY="force")
        self.assertEqual(closed.returncode, 0, closed.stderr)
        self.assertTrue(closed.stdout.startswith(b"kept="), closed.stdout)
        with tarfile.open(Path(closed.stdout.decode().strip().removeprefix("kept="))) as archive:
            self.assertEqual(archive.extractfile(str(path).lstrip("/")).read(), data)

    def test_claude_launch_keeps_token_out_of_exec_arguments(self):
        result = self.create()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.env.update(REAL_BASH=shutil.which("bash"), REAL_ENV=shutil.which("env"),
                        EXEC_TRACE=str(self.root / "exec-trace"), LAUNCH_RESULT=str(self.root / "launch-result"))
        for name in ("bash", "env"):
            self.executable(self.bin / name, '''#!/usr/bin/env python3
import json, os, sys
with open(os.environ["EXEC_TRACE"], "a") as trace:
    trace.write(json.dumps(sys.argv) + "\\n")
os.execv(os.environ["REAL_" + os.path.basename(sys.argv[0]).upper()], sys.argv)
''')
        harness = self.root / "harness"
        self.executable(harness, '''#!/usr/bin/env python3
import json, os, sys
with open(os.environ["LAUNCH_RESULT"], "w") as result:
    json.dump({"argv": sys.argv, "token": os.environ.get("CLAUDE_CODE_OAUTH_TOKEN")}, result)
''')

        def launch(output):
            Path(self.env["EXEC_TRACE"]).write_text("")
            Path(self.env["LAUNCH_RESULT"]).unlink(missing_ok=True)
            prefix = dict(field.split("=", 1) for field in output.decode().strip().split("\t"))["remote-prefix"]
            return subprocess.run([self.env["REAL_BASH"], "-c", prefix + " " + shlex.quote("exec " + shlex.quote(str(harness)))],
                                  env=self.env, capture_output=True, start_new_session=True)

        launched = launch(result.stdout)
        self.assertEqual(launched.returncode, 0, launched.stderr)
        self.assertEqual(json.loads(Path(self.env["LAUNCH_RESULT"]).read_text())["token"], "claude-secret-fixture")
        self.assertNotIn("claude-secret-fixture", Path(self.env["EXEC_TRACE"]).read_text())
        (Path(self.row["account"]) / "setup-token").unlink()
        self.assertNotEqual(launch(result.stdout).returncode, 0)
        self.assertFalse(Path(self.env["LAUNCH_RESULT"]).exists())

    def test_existing_clone_runs_setup_once_after_private_file_delivery(self):
        """The SSH provider's preliminary claim must not run consumer setup."""
        self.copy_tree(PACKAGE.parent / "worktree/scripts",
                       self.source / ".agents/skills/worktree/scripts", dirs_exist_ok=True)
        self.copy_tree(PACKAGE.parent / "github/scripts/lib",
                       self.source / ".agents/skills/github/scripts/lib")
        (self.source / "kendex.settings.toml").write_text('''[env]
WORKTREE_DEFAULT_BRANCH = "main"
WORKTREE_SYMLINKS = ".env.local .agents"
WORKTREE_SETUP_CMD = 'mkdir -p tmp; SECRET=; if test -f .env.local; then . ./.env.local; fi; printf "%s\\n" "$SECRET" >> tmp/setup-marker'
''')
        for args in (("branch", "-M", "main"), ("add", "."),
                     ("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "setup dependencies")):
            subprocess.run([self.env["REAL_GIT"], "-C", str(self.source), *args], check=True, capture_output=True)
        original = self.script.read_text()
        rule = 'create_worktree(row, args.item, create_flags(row, args.item, args.relaunch or args.reuse), preliminary=True)'
        self.assertEqual(original.count(rule), 1)
        for control in (False, True):
            with self.subTest(control=control), tempfile.TemporaryDirectory() as scratch:
                provider = original.replace(rule, rule.replace(", preliminary=True", "")) if control else original
                self.script = Path(scratch) / "orch/scripts/lane-host-ssh"
                self.executable(self.script, provider)
                if control:
                    self.assertNotEqual(self.script.read_text(), original)
                self.row["clone"] = str(self.root / ("control-clone" if control else "setup-clone"))
                self.inventory.write_text(json.dumps([self.row]))
                subprocess.run([self.env["REAL_GIT"], "clone", "-q", str(self.source), self.row["clone"]],
                               check=True, capture_output=True)
                for key, value in (("gc.auto", "0"), ("maintenance.auto", "false")):
                    subprocess.run([self.env["REAL_GIT"], "-C", self.row["clone"], "config", key, value],
                                   check=True, capture_output=True)
                self.assertFalse(Path(self.row["clone"], ".env.local").exists())
                result = self.create()
                self.assertEqual(result.returncode, 0, result.stderr)
                path = Path(dict(field.split("=", 1) for field in result.stdout.decode().strip().split("\t"))["path"])
                writes = (path / "tmp/setup-marker").read_text().splitlines()
                if control:
                    self.assertEqual(writes, ["", "private-fixture"])
                    with self.assertRaises(AssertionError):
                        self.assertEqual(writes, ["private-fixture"])
                else:
                    self.assertEqual(writes, ["private-fixture"])

    def test_existing_clone_finishes_real_worktree_setup(self):
        scripts = self.source / ".agents/skills/worktree/scripts"
        self.copy_tree(PACKAGE.parent / "worktree/scripts", scripts, dirs_exist_ok=True)
        (self.source / "kendex.settings.toml").write_text('[env]\nWORKTREE_DEFAULT_BRANCH = "main"\nWORKTREE_SYMLINKS = ".env.local .agents"\nWORKTREE_COPIES = "copy-config"\n')
        with (self.source / ".gitignore").open("a") as ignore:
            ignore.write("copy-config\ncopy-added\n")
        for args in (("branch", "-M", "main"), ("add", "."), ("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "worktree fixture")):
            subprocess.run([self.env["REAL_GIT"], "-C", str(self.source), *args], check=True, capture_output=True)
        self.row["clone"] = str(self.root / "production")
        self.inventory.write_text(json.dumps([self.row]))
        subprocess.run([self.env["REAL_GIT"], "clone", "-q", str(self.source), self.row["clone"]], check=True)
        # Host-local files the clone holds untracked, for the copy settings to reach.
        for local, text in (("copy-config", "copied"), ("copy-added", "added")):
            Path(self.row["clone"], local).write_text(text)
        result = self.create()
        self.assertEqual(result.returncode, 0, result.stderr)
        path = Path(dict(field.split("=", 1) for field in result.stdout.decode().strip().split("\t"))["path"])
        # The hosted lane path, the same in every lane of the repository.
        self.assertEqual(path, self.root.resolve() / ".worktrees/production/lane")
        self.assertEqual((path / ".env.local").read_bytes(), (Path(self.row["clone"]) / ".env.local").read_bytes())
        # The first setup, before preparation, already copies it.
        self.assertEqual((path / "copy-config").read_text(), "copied")
        self.assertFalse((path / "copy-added").exists())
        self.source.joinpath("kendex.settings.toml").write_text('[env]\nWORKTREE_DEFAULT_BRANCH = "main"\nWORKTREE_SYMLINKS = ".env.local .agents"\nWORKTREE_COPIES = "copy-config copy-added"\n')
        subprocess.run([self.env["REAL_GIT"], "-C", str(self.source), "add", "kendex.settings.toml"], check=True)
        subprocess.run([self.env["REAL_GIT"], "-C", str(self.source), "-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "new remote settings"], check=True)
        updated = self.create("--reuse")
        self.assertEqual(updated.returncode, 0, updated.stderr)
        self.assertIn('copy-added', Path(self.row["clone"]).joinpath("kendex.settings.toml").read_text())
        self.assertEqual((path / "copy-added").read_text(), "added")
        before = (Path(self.row["clone"]) / ".env.local").read_bytes()
        (self.source / ".env.local").write_text("SECRET=changed\n")
        refused = self.create()
        self.assertEqual(refused.returncode, 75, refused.stderr)
        self.assertEqual((Path(self.row["clone"]) / ".env.local").read_bytes(), before)

    def test_close_after_lane_removes_worktree(self):
        self.real_worktree_source(".env.local .agents")
        self.row["clone"] = str(self.root / "production")
        self.inventory.write_text(json.dumps([self.row]))
        made = self.create()
        self.assertEqual(made.returncode, 0, made.stderr)
        clone = Path(self.row["clone"])
        self.git(clone, "worktree", "remove", self.fields(made.stdout)["path"])
        dirty = clone / "untracked"
        dirty.write_text("keep")
        self.assertEqual(self.call("close", "--item", "TEST-1").returncode, 3)
        self.assertEqual(dirty.read_text(), "keep")
        dirty.unlink()

        # An older remove could drop the checkout before joining its held
        # mailbox. An ordinary close still settles that item's legacy hold.
        mail = clone / "tmp/lane-mail"
        held = mail / ".TEST-1.ABCDEF" / "TEST-1"
        other = mail / ".OTHER-1.ABCDEF" / "OTHER-1"
        notice = b'{"kind":"notice","text":"held during removal"}\n'
        for box in (held, other):
            box.mkdir(parents=True)
            (box / "to-overseer.jsonl").write_bytes(notice)
        destination = mail / "TEST-1"
        destination.mkdir()

        closed = self.call("close", "--item", "TEST-1")
        self.assertEqual(closed.returncode, 0, closed.stderr)
        self.assertEqual((destination / "to-overseer.jsonl").read_bytes(), notice)
        self.assertFalse(held.parent.exists())
        self.assertEqual((other / "to-overseer.jsonl").read_bytes(), notice)
        self.assertEqual(self.call("list").stdout, b"owner/repo/TEST-1\tavailable\t-\tlane.example\n")

    def test_a_clone_holding_nothing_of_the_item_answers_each_verb_empty(self):
        """A finished close leaves nothing of TEST-1, and so does a create for
        another item on the same clone after it: stop, status and close each
        give the empty answer the protocol states, resolve no worktree path and
        leave the other item's marker and worktree as they were. One control
        is the marker test below, a missing or other marker beside TEST-1's
        standing worktree still refusing as unowned; the other is the mutant
        here, without the absent answer."""
        self.assertEqual(self.create().returncode, 0)
        self.assertEqual(self.call("close", "--item", "TEST-1").returncode, 0)
        clone = Path(self.row["clone"])
        worktree = Path(self.row["clone"] + "-worktree")
        # verb|arguments|stdout
        answers = (("stop", ("--harness", "claude"), b"stopped item=TEST-1 processes=0\n"),
                   ("status", ("--harness", "claude"), b"exited\n"),
                   ("close", ("--merged",), b"closed=absent item=TEST-1\n"))

        def ask(verb, extra):
            before = (self.root / "calls").read_text()
            result = self.call(verb, "--item", "TEST-1", *extra)
            return result, (self.root / "calls").read_text()[len(before):]

        for holder in (None, "OTHER-1"):
            if holder:
                self.inventory.write_text(json.dumps([{**self.row, "item": holder}]))
                made = self.call("create", "--item", holder, "--repo", "owner/repo", "--harness", "claude",
                                 "--account", str(self.account))
                self.assertEqual(made.returncode, 0, made.stderr)
                self.inventory.write_text(json.dumps([self.row]))
                (worktree / "tmp").mkdir(exist_ok=True)
                (worktree / "tmp/other.json").write_text("keep")
            for verb, extra, expected in answers:
                with self.subTest(holder=holder, verb=verb):
                    result, calls = ask(verb, extra)
                    self.assertEqual((result.returncode, result.stdout), (0, expected), result.stderr)
                    self.assertNotIn("worktree path TEST-1", calls)
        self.assertEqual((clone / ".git/lane-host-item").read_text(), "OTHER-1\n")
        self.assertEqual((worktree / "tmp/other.json").read_text(), "keep")
        original = self.script.read_text()
        answer = 'owner == b"other"'
        self.assertEqual(original.count(answer), 1)
        self.script.write_text(original.replace(answer, "False"))
        for verb, extra, _ in answers:
            with self.subTest(control=verb):
                result, _ = ask(verb, extra)
                self.assertEqual((result.returncode, result.stdout), (75, b""), result.stderr)
        self.script.write_text(original)

    def remove_clone(self, worktree_stands):
        self.assertEqual(self.create().returncode, 0)
        worktree = Path(self.row["clone"] + "-worktree")
        shutil.rmtree(self.row["clone"])
        if not worktree_stands:
            shutil.rmtree(worktree)
        return worktree

    def standing_paths(self):
        return {Path(parent, name) for parent, dirs, files in os.walk(self.root) for name in dirs + files}

    def close_over_a_gone_clone(self):
        before = self.standing_paths()
        closed = self.call("close", "--item", "TEST-1")
        self.assertEqual((closed.returncode, closed.stdout, closed.stderr), (0, b"closed=absent item=TEST-1\n", b""))
        self.assertEqual(before - self.standing_paths(), set())

    def test_close_over_a_gone_clone_answers_absent_and_removes_nothing(self):
        self.remove_clone(worktree_stands=False)
        self.close_over_a_gone_clone()
        original = self.script.read_text()
        answer = 'not owner and verb == "close" or '
        self.assertEqual(original.count(answer), 1)
        self.script.write_text(original.replace(answer, ""))
        refused = self.call("close", "--item", "TEST-1")
        self.script.write_text(original)
        self.assertEqual((refused.returncode, refused.stdout, refused.stderr),
                         (75, b"", b"lane-host-ssh: close-unowned item=TEST-1\n"))

    def test_close_over_a_gone_clone_leaves_a_standing_worktree_directory(self):
        worktree = self.remove_clone(worktree_stands=True)
        self.close_over_a_gone_clone()
        self.assertTrue(worktree.is_dir())

    def test_stop_and_status_over_a_gone_clone_refuse_as_unowned(self):
        self.remove_clone(worktree_stands=False)
        for verb in ("stop", "status"):
            with self.subTest(verb=verb):
                result = self.call(verb, "--item", "TEST-1", "--harness", "claude")
                self.assertEqual((result.returncode, result.stdout, result.stderr),
                                 (75, b"", f"lane-host-ssh: {verb}-unowned item=TEST-1\n".encode()))

    def creation_overlap(self, expect_busy, channel_loss=False):
        """An installer acknowledgement fixes the pre-worktree interval.

        Every child has a parent deadline. The pipe releases create even when
        an assertion rejects the unlocked control, before scratch is removed.
        """
        self.install_provider_support(self.script)
        self.fake_npm()
        if not (self.source / "ui/package-lock.json").exists():
            self.seed_source(".gitignore", (self.source / ".gitignore").read_text() + "ui/node_modules/\n")
            self.seed_source("kendex.settings.toml", '[env]\nWORKTREE_SYMLINKS = "ui/node_modules"\n')
            self.seed_source("ui/package-lock.json", '{"lockfileVersion":3}\n')
        entered = self.root / "install-entered"
        release = self.root / "install-release"
        # Opening both ends here lets cleanup release a child even if its
        # installer failed before it opened the pipe for reading.
        os.mkfifo(release)
        descriptor = os.open(release, os.O_RDWR | os.O_NONBLOCK)
        npm = self.bin / "npm"
        source = npm.read_text()
        anchor = "rm -rf node_modules"
        self.assertEqual(source.count(anchor), 1)
        npm.write_text(source.replace(anchor, 'printf ready > "$SSH_TEST_ENTERED"\n'
                                      'read -r _ < "$SSH_TEST_RELEASE"\n' + anchor))
        command = [str(self.script), "create", "--item", "TEST-1", "--repo", "owner/repo",
                   "--harness", "claude", "--account", str(self.account)]
        environment = {**self.env, "SSH_TEST_ENTERED": str(entered), "SSH_TEST_RELEASE": str(release)}
        transport_source = (self.bin / "ssh").read_text()
        cut_descriptor = None
        if channel_loss:
            cut = self.root / "channel-cut"
            lost = self.root / "channel-lost"
            os.mkfifo(cut)
            cut_descriptor = os.open(cut, os.O_RDWR | os.O_NONBLOCK)
            environment.update(SSH_TEST_CUT_CHANNEL=str(cut), SSH_TEST_CHANNEL_LOST=str(lost),
                               SSH_TEST_BASH=shutil.which("bash"))
            self.channel_transport()
        child = subprocess.Popen(command, cwd=self.root, env=environment,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            deadline = time.monotonic() + 10
            while not entered.exists():
                self.assertIsNone(child.poll(), "create exited before installer acknowledgement")
                self.assertLess(time.monotonic(), deadline, "installer never acknowledged entry")
                time.sleep(0.01)
            clone = Path(self.row["clone"])
            self.assertFalse((clone / ".git/lane-host-item").exists())
            self.assertFalse(Path(str(clone) + "-worktree").exists())
            if channel_loss:
                os.write(cut_descriptor, b"close\n")
                deadline = time.monotonic() + 10
                while not lost.exists():
                    self.assertLess(time.monotonic(), deadline, "transport never acknowledged channel closure")
                    time.sleep(0.01)
            answers = (("status", ("--harness", "claude"), b"exited\n"),
                       ("stop", ("--harness", "claude"), b"stopped item=TEST-1 processes=0\n"),
                       ("close", (), b"closed=absent item=TEST-1\n"))
            results = []
            for verb, extra, absent in answers:
                result = subprocess.run([str(self.script), verb, "--item", "TEST-1", *extra],
                                        cwd=self.root, env=self.env, capture_output=True, timeout=10)
                results.append(result)
                expected = (75, b"") if expect_busy else (0, absent)
                self.assertEqual((result.returncode, result.stdout), expected, result.stderr)
            if expect_busy and not channel_loss:
                competing = subprocess.run(command, cwd=self.root, env=self.env,
                                           capture_output=True, timeout=10)
                self.assertEqual((competing.returncode, competing.stdout), (75, b""), competing.stderr)
            return results
        finally:
            os.write(descriptor, b"continue\n")
            os.close(descriptor)
            if cut_descriptor is not None:
                os.close(cut_descriptor)
            try:
                output, error = child.communicate(timeout=20)
            except subprocess.TimeoutExpired:
                child.kill()
                child.communicate(timeout=10)
                raise
            finally:
                child.stdout.close()
                child.stderr.close()
                entered.unlink(missing_ok=True)
                release.unlink(missing_ok=True)
                if channel_loss:
                    cut.unlink(missing_ok=True)
                    lost.unlink(missing_ok=True)
                    (self.bin / "ssh").write_text(transport_source)
            if channel_loss and expect_busy:
                self.assertGreaterEqual(child.returncode, 128, error)
                self.assertEqual(output, b"")
                self.assertFalse(Path(self.row["clone"] + "-worktree").exists())
                self.assertFalse((clone / ".git/lane-host-item").exists())
            else:
                self.assertEqual(child.returncode, 0, error)
                self.assertTrue(Path(self.row["clone"] + "-worktree").is_dir())

    def channel_transport(self):
        """Close the lock channel at the acknowledged installer interval.

        Closing the remote input and local reply stream models OpenSSH
        ChannelTimeout without killing the active remote installer. The
        transport retains its child handle until that installer finishes.
        """
        self.executable(self.bin / "ssh", '''#!/usr/bin/env python3
import os, pathlib, subprocess, sys, threading
command = sys.argv[-1]
environment = {key: value for key, value in os.environ.items()
               if key in ("HOME", "PATH") or key.startswith(("SSH_TEST_", "REAL_"))}
if "orch_take_lock 9" not in command or "SSH_TEST_CUT_CHANNEL" not in os.environ:
    os.execve(os.environ.get("SSH_TEST_BASH", "'''+shutil.which("bash")+'''"),
              ["bash", "-c", command], environment)
child = subprocess.Popen([os.environ["SSH_TEST_BASH"], "-c", command],
                         env=environment, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
closed = threading.Event()
def forward():
    try:
        while True:
            data = os.read(0, 65536)
            if not data:
                break
            child.stdin.write(data)
            child.stdin.flush()
    except (BrokenPipeError, ValueError):
        pass
    finally:
        child.stdin.close()
def expire():
    with open(os.environ["SSH_TEST_CUT_CHANNEL"]) as trigger:
        trigger.readline()
    closed.set()
    child.stdin.close()
    os.close(1)
    pathlib.Path(os.environ["SSH_TEST_CHANNEL_LOST"]).touch()
threading.Thread(target=forward, daemon=True).start()
threading.Thread(target=expire, daemon=True).start()
while True:
    data = os.read(child.stdout.fileno(), 65536)
    if not data:
        break
    if not closed.is_set():
        os.write(1, data)
code = child.wait(timeout=20)
sys.exit(255 if closed.is_set() else code)
''')

    def test_control_separate_work_channel_loses_ownership_during_install(self):
        original = self.script.read_text()
        rule = '    if "session" in row:\n        result = row["session"].request(script, args, data or b"")'
        self.assertEqual(original.count(rule), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(rule, rule.replace('if "session" in row:', 'if False:')))
            self.assertNotEqual(self.script.read_text(), original)
            with self.assertRaises(AssertionError):
                self.creation_overlap(expect_busy=True, channel_loss=True)

    def stalled_channel_shutdown(self, verb, ignore_term=False, deadline=18):
        """A parent deadline bounds a transport held after remote EOF."""
        entered = self.root / "shutdown-entered"
        release = self.root / "shutdown-release"
        entered.unlink(missing_ok=True)
        release.unlink(missing_ok=True)
        os.mkfifo(release)
        descriptor = os.open(release, os.O_RDWR | os.O_NONBLOCK)
        transport = self.bin / "ssh"
        original = transport.read_text()
        anchor = 'exec bash -c "${!#}"'
        self.assertEqual(original.count(anchor), 1)
        transport.write_text(original.replace(anchor, '''bash -c "${!#}"
if [[ -n "${SSH_TEST_STALL_EOF:-}" ]]; then
  if [[ "${SSH_TEST_IGNORE_TERM:-}" == yes ]]; then trap '' TERM; fi
  printf ready > "$SSH_TEST_STALL_EOF"
  read -r _ < "$SSH_TEST_SHUTDOWN_RELEASE"
fi'''))
        arguments = [verb, "--item", "TEST-1"]
        if verb == "create":
            arguments += ["--repo", "owner/repo", "--harness", "claude", "--account", str(self.account), "--reuse"]
        elif verb in ("status", "stop"):
            arguments += ["--harness", "claude"]
        environment = {**self.env, "SSH_TEST_STALL_EOF": str(entered),
                       "SSH_TEST_SHUTDOWN_RELEASE": str(release),
                       "SSH_TEST_IGNORE_TERM": "yes" if ignore_term else "no"}
        child = subprocess.Popen([str(self.script), *arguments], cwd=self.root,
                                 env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            output, error = child.communicate(timeout=deadline)
            self.assertTrue(entered.exists(), "transport never acknowledged remote EOF")
            # Every step ran before the stall, so the call may have acted.
            self.assertEqual(child.returncode, 255, error)
            self.assertTrue(recorded_cause(error).startswith(b"lane-host-ssh: ownership-lock-failed "), error)
            if verb != "close":
                self.assertEqual(output, b"")
        finally:
            os.write(descriptor, b"continue\n")
            os.close(descriptor)
            try:
                child.communicate(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.communicate(timeout=10)
                raise
            finally:
                child.stdout.close()
                child.stderr.close()
                transport.write_text(original)

    def test_lifecycle_shutdown_refuses_stalled_eof_with_bounded_reaping(self):
        self.assertEqual(self.create().returncode, 0)
        for verb, ignore_term in (("create", False), ("status", True), ("stop", False), ("close", False)):
            with self.subTest(verb=verb, ignore_term=ignore_term):
                self.stalled_channel_shutdown(verb, ignore_term=ignore_term)

    def test_control_unbounded_shutdown_omits_the_wait_deadline(self):
        original = self.script.read_text()
        rule = 'return self.process.wait(timeout=5)'
        self.assertEqual(original.count(rule), 1)
        for control in (False, True):
            with self.subTest(control=control), tempfile.TemporaryFile() as errors:
                self.script.write_text(original.replace(rule, 'return self.process.wait()') if control else original)
                lifecycle = runpy.run_path(str(self.script))["LifecycleSession"]
                session = lifecycle.__new__(lifecycle)
                session.errors = errors
                session.process = mock.Mock()
                session.close()
                if control:
                    with self.assertRaises(AssertionError):
                        session.process.wait.assert_called_once_with(timeout=5)
                else:
                    session.process.wait.assert_called_once_with(timeout=5)

    def test_truncated_lifecycle_request_performs_no_remote_effect(self):
        """A controller killed mid-write cannot execute a partial request."""
        original = self.script.read_text()
        rules = (("command", '  test "$((arrived + 0))" -eq "$command_size" || exit 1'),
                 ("input", '  test "$((arrived + 0))" -eq "$input_size" || exit 1'))
        for field, rule in rules:
            self.assertEqual(original.count(rule), 1)
            for control in (False, True):
                with self.subTest(field=field, control=control), tempfile.TemporaryDirectory() as scratch:
                    script = Path(scratch) / "orch/scripts/lane-host-ssh"
                    self.executable(script, original.replace(rule, "  :") if control else original)
                    module = runpy.run_path(str(script))
                    with mock.patch.dict(os.environ, self.env, clear=True):
                        session = module["LifecycleSession"](self.row)
                    try:
                        self.assertEqual(session.process.stdout.readline(), b"owned\n")
                        target = self.root / f"cut-{field}-{control}"
                        command = ('cat > ' + shlex.quote(str(target)) + '\n').encode()
                        data = b"cut data\x00\n"
                        sizes = (len(command) + (3 if field == "command" else 0),
                                 len(data) + (3 if field == "input" else 0))
                        # A short command has no input; otherwise those bytes
                        # would fill the declared command rather than cut it.
                        if field == "command":
                            data = b""
                            sizes = (sizes[0], 0)
                        session.process.stdin.write(f"{sizes[0]} {sizes[1]}\n".encode() + command + data)
                        session.process.stdin.close()
                        session.process.wait(timeout=10)
                        if control:
                            with self.assertRaises(AssertionError):
                                self.assertFalse(target.exists())
                        else:
                            self.assertFalse(target.exists())
                    finally:
                        session.close()

    def test_creation_keeps_work_exclusive_until_its_owner_finishes(self):
        clone = self.row["clone"]
        for channel_loss in (False, True):
            with self.subTest(channel_loss=channel_loss):
                self.row["clone"] = clone + ("-lost" if channel_loss else "-kept")
                self.inventory.write_text(json.dumps([self.row]))
                self.creation_overlap(expect_busy=True, channel_loss=channel_loss)
                # The channel ended, so lifecycle calls can read the completed
                # sandbox or the absent result of the interrupted create.
                for verb in ("status", "stop"):
                    result = self.call(verb, "--item", "TEST-1", "--harness", "claude")
                    self.assertEqual(result.returncode, 0, result.stderr)
                closed = self.call("close", "--item", "TEST-1")
                self.assertEqual(closed.returncode, 0, closed.stderr)
                self.assertFalse(Path(self.row["clone"] + "-worktree").exists())
                absent = self.call("close", "--item", "TEST-1")
                self.assertEqual((absent.returncode, absent.stdout), (0, b"closed=absent item=TEST-1\n"), absent.stderr)

    def test_control_unlocked_create_returns_absent_while_install_is_unfinished(self):
        original = self.script.read_text()
        rule = "with ownership_lock(row) as locked:"
        imports = "from contextlib import contextmanager"
        self.assertEqual(original.count(rule), 1)
        self.assertEqual(original.count(imports), 1)
        with tempfile.TemporaryDirectory() as control:
            self.script = Path(control) / "orch/scripts/lane-host-ssh"
            self.executable(self.script, original.replace(imports, imports + ", nullcontext")
                            .replace(rule, "with nullcontext(row) as locked:"))
            self.assertNotEqual(self.script.read_text(), original)
            results = self.creation_overlap(expect_busy=False)
            with self.assertRaises(AssertionError):
                self.assertEqual([(result.returncode, result.stdout) for result in results],
                                 [(75, b"")] * len(results))

    def test_close_requires_provider_marker_before_worktree_lookup(self):
        self.assertEqual(self.create().returncode, 0)
        marker = Path(self.row["clone"]) / ".git/lane-host-item"
        worktree = Path(self.row["clone"] + "-worktree")
        private = worktree / "tmp/private.json"
        private.parent.mkdir(exist_ok=True)
        private.write_text("keep")
        for owner in (None, "OTHER-1"):
            with self.subTest(owner=owner):
                if owner is None:
                    marker.unlink()
                else:
                    marker.write_text(owner + "\n")
                before = (self.root / "calls").read_text()
                refused = self.call("close", "--item", "TEST-1")
                self.assertEqual(refused.returncode, 75, refused.stderr)
                self.assertIn(b"close-unowned item=TEST-1", refused.stderr)
                self.assertNotIn("worktree path TEST-1", (self.root / "calls").read_text()[len(before):])
                self.assertEqual(private.read_text(), "keep")
                self.assertFalse((Path(self.env["ORCH_ARCHIVE_ROOT"]) / "repo/TEST-1").exists())

    def test_existing_clone_refuses_other_repository(self):
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        before = (self.root / "calls").read_text()
        refused = self.create("--reuse", SSH_TEST_REPO_NAME="other/repo")
        self.assertEqual(refused.returncode, 1, refused.stderr)
        self.assertIn(b"origin-mismatch expected=owner/repo actual=other/repo", refused.stderr)
        self.assertNotIn("worktree create TEST-1", (self.root / "calls").read_text()[len(before):])
        self.assertEqual((clone / ".git/lane-host-item").read_text(), "TEST-1\n")

    def test_close_archives_before_delete(self):
        for state in ("present", "removed"):
            with self.subTest(state=state):
                self.row["clone"] = str(self.root / state)
                self.inventory.write_text(json.dumps([self.row]))
                self.assertEqual(self.create().returncode, 0)
                clone = Path(self.row["clone"])
                worktree = Path(self.row["clone"] + "-worktree")
                for directory in (clone / "tmp", worktree / "tmp"):
                    directory.mkdir(exist_ok=True)
                (clone / "tmp/clone.json").write_bytes(b'"clone-record"\n')
                (worktree / "tmp/return.json").write_bytes(b'"worktree-record"\n')
                (worktree / "tmp/linked.json").symlink_to(clone / "tmp/clone.json")
                if state == "removed":
                    subprocess.run([self.env["REAL_GIT"], "-C", str(clone), "worktree", "remove", "--force", str(worktree)], check=True)
                output = self.root / (state + ".stdout")
                with output.open("wb") as stream:
                    closed = subprocess.run([str(self.script), "close", "--item", "TEST-1"], cwd=self.root,
                                            env={**self.env, "SSH_TEST_CLOSE_STDOUT": str(output)}, stdout=stream, stderr=subprocess.PIPE)
                self.assertEqual(closed.returncode, 0, closed.stderr)
                line = output.read_text().strip()
                self.assertTrue(line.startswith("kept="), line)
                archive = Path(line.removeprefix("kept="))
                self.assertEqual(archive.parent, Path(self.env["ORCH_ARCHIVE_ROOT"]) / "repo/TEST-1")
                self.assertEqual(archive.stat().st_mode & 0o777, 0o600)
                with tarfile.open(archive) as saved:
                    self.assertEqual(saved.extractfile(str(clone / "tmp/clone.json").lstrip("/")).read(), b'"clone-record"\n')
                    member = str(worktree / "tmp/return.json").lstrip("/")
                    if state == "removed":
                        self.assertNotIn(member, saved.getnames())
                    else:
                        self.assertEqual(saved.extractfile(member).read(), b'"worktree-record"\n')
                        self.assertEqual(saved.extractfile(str(worktree / "tmp/linked.json").lstrip("/")).read(), b'"clone-record"\n')
                self.assertFalse(worktree.exists())
                self.assertFalse((clone / ".git/lane-host-item").exists())
                if state == "present":
                    self.assertIn("before-delete:" + line, (self.root / "calls").read_text())

    def test_close_lists_the_clones_saved_copies_where_no_live_state_remains(self):
        # The merge's close-out removed the live state after saving its copy
        # in the clone; a worktree copy is no saved copy, so the list a reader
        # takes the merge's copy from names the clone's alone.
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        worktree = Path(self.row["clone"] + "-worktree")
        for directory in (clone / "tmp/cycle-state", worktree / "tmp/cycle-state"):
            directory.mkdir(parents=True, exist_ok=True)
        for pr in (6, 7):
            (clone / f"tmp/cycle-state/workflow-state-pr-{pr}.json").write_text(f'{{"cycles": {pr}}}')
        (worktree / "tmp/cycle-state/workflow-state-pr-7.json").write_text('{"cycles": 9}')
        closed = self.call("close", "--item", "TEST-1")
        self.assertEqual(closed.returncode, 0, closed.stderr)
        archive = Path(closed.stdout.decode().strip().removeprefix("kept="))
        listed = [str(clone / f"tmp/cycle-state/workflow-state-pr-{pr}.json").lstrip("/") for pr in (6, 7)]
        with tarfile.open(archive) as saved:
            self.assertEqual(saved.extractfile("lane-host-state").read(), b"\n")
            self.assertEqual(saved.extractfile("lane-host-saved").read().decode().splitlines(), listed)
            self.assertEqual(saved.extractfile(listed[1]).read(), b'{"cycles": 7}')

    def test_close_accepts_merged_and_keeps_the_whole_archive(self):
        # The close passes --merged on a merged full close; a static host cuts
        # nothing, so every tmp record stays in the archive. The control is the
        # parser without the flag, which refuses the close.
        self.assertEqual(self.create().returncode, 0)
        clone = Path(self.row["clone"])
        worktree = Path(self.row["clone"] + "-worktree")
        for directory in (clone / "tmp", worktree / "tmp"):
            directory.mkdir(exist_ok=True)
        (clone / "tmp/clone.json").write_bytes(b'"clone-record"\n')
        (worktree / "tmp/return.json").write_bytes(b'"worktree-record"\n')
        original = self.script.read_text()
        flag = '        if verb == "close":\n            action.add_argument("--merged", action="store_true")\n'
        self.assertEqual(original.count(flag), 1)
        self.script.write_text(original.replace(flag, ""))
        mutant = self.call("close", "--item", "TEST-1", "--merged")
        self.assertEqual(mutant.returncode, 2, mutant.stderr)
        self.script.write_text(original)
        closed = self.call("close", "--item", "TEST-1", "--merged")
        self.assertEqual(closed.returncode, 0, closed.stderr)
        line = closed.stdout.decode().strip()
        self.assertTrue(line.startswith("kept="), line)
        with tarfile.open(line.removeprefix("kept=")) as saved:
            self.assertEqual(saved.extractfile(str(clone / "tmp/clone.json").lstrip("/")).read(), b'"clone-record"\n')
            self.assertEqual(saved.extractfile(str(worktree / "tmp/return.json").lstrip("/")).read(),
                             b'"worktree-record"\n')
        self.assertFalse(worktree.exists())

    def preservation_host(self, *, unreadable_merge=False, legacy=False):
        # Keep runtime discovery on the suite environment. Only the fixture's
        # subprocesses use the temporary HOME and XDG paths.
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        for key in ("GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS", "ORCH_ARCHIVE_ROOT"):
            self.env.pop(key, None)
        self.copy_tree(PACKAGE.parent / "github/scripts/lib",
                       self.source / ".agents/skills/github/scripts/lib", dirs_exist_ok=True)
        self.real_worktree_source(".env.local .agents")
        if unreadable_merge or legacy:
            tools = self.root / "merge-check-tools"
            tools.mkdir()
            self.executable(tools / "git", '''#!/bin/bash
if [[ "$*" == "-C $MERGE_CHECKOUT rev-parse --verify HEAD" ]]; then exit 1; fi
exec "$REAL_GIT" "$@"
''')
            worktree = self.source / ".agents/skills/worktree/scripts/worktree"
            worktree.rename(worktree.with_name("worktree-real"))
            self.executable(worktree, f'''#!/bin/bash
if [[ "$1" == preserve-branch && {str(legacy).lower()} == true ]]; then
  printf 'worktree-command-unknown: preserve-branch\\n  Usage: %s create|merged|push|remove\\nRun: %s --help\\n' "$0" "$0" >&2
  exit 1
fi
if [[ "$1" == merged && {str(unreadable_merge).lower()} == true ]]; then
  export MERGE_CHECKOUT="$3" PATH={shlex.quote(str(tools))}:"$PATH"
fi
if [[ "$1" == push-read-trusted ]]; then
  printf 'preservation-trusted-read %s\\n' "$3" >> "$SSH_TEST_LOG"
  [[ "${{SSH_TEST_PRESERVE_READ_REFUSED:-}}" != 1 ]] || exit 1
fi
exec "${{BASH_SOURCE[0]%/*}}/worktree-real" "$@"
''')
            scripts = [".agents/skills/worktree/scripts"]
            if legacy:
                runtime = ".agents/skills/orch/scripts/orch-runtime"
                self.executable(self.source / runtime, '''#!/bin/bash
if [[ "$1" == op ]]; then
  previous=
  for argument in "$@"; do
    if [[ "$previous" == --request-json ]]; then
      if jq -e '.op == "record-push" and .mode == "branch"' <<<"$argument" >/dev/null 2>&1; then
        printf 'preservation-branch-record-push\\n' >> "$SSH_TEST_LOG"
      fi
      break
    fi
    previous="$argument"
  done
fi
''' + f'exec {shlex.quote(str(self.runtime_binary()))} "$@"\n')
                scripts.append(runtime)
            self.git(self.source, "add", "--", *scripts)
            self.git(self.source, "commit", "-qm", "plant the specified host proof responses")
        _, path = self.seed_hosted_checkout(real_worktree=True)
        return path, self.commit_in_tree(path, "preserved", "the lane's exact tip\n")

    def test_close_preserves_the_exact_tip_or_reports_the_checkout_absent(self):
        for merged_status, legacy in ((0, False), (1, False), (2, False), (None, False), (2, True)):
            with self.subTest(merged_status=merged_status, legacy=legacy):
                case = type(self)()
                self.addCleanup(case.doCleanups)
                case.setUp()
                path, head = case.preservation_host(unreadable_merge=merged_status == 2, legacy=legacy)
                clone = Path(case.row["clone"])
                if legacy:
                    case.git(path, "config", "--worktree", "user.name", "Fixture worker")
                if merged_status == 0:
                    case.git(case.source, "fetch", str(path), "HEAD")
                    case.git(case.source, "merge", "--ff-only", "FETCH_HEAD")
                if merged_status is None:
                    case.git(clone, "worktree", "remove", str(path))
                if merged_status is not None:
                    merged = subprocess.run([str(clone / ".agents/skills/worktree/scripts/worktree"),
                                             "merged", "--checkout", str(path)], cwd=clone, env=case.env,
                                            capture_output=True)
                    self.assertEqual(merged.returncode, merged_status, merged.stderr)
                closed = case.call("close", "--item", "TEST-1", "--preserve-branch")
                self.assertEqual(closed.returncode, 0, closed.stderr)
                tip = "absent" if merged_status is None else head
                self.assertEqual(closed.stdout, f"preserved={tip}\n".encode())
                self.assertFalse(path.exists())
                self.assertFalse((clone / ".git/lane-host-item").exists())
                self.assertEqual(case.git(clone, "branch", "--list", "test-1").strip(),
                                 b"" if merged_status == 0 else b"test-1")
                remote = case.git(case.source, "for-each-ref", "--format=%(objectname)", "refs/heads/test-1")
                self.assertEqual(remote.strip(), head.encode() if merged_status in (1, 2) else b"")
                if legacy:
                    calls = case.log_since(0)
                    self.assertEqual(calls.count("preservation-branch-record-push"), 1)
                    self.assertIn("preservation-trusted-read refs/heads/test-1", calls)

    def assert_preservation_refused(self, path, head, cause, **env):
        closed = self.call("close", "--item", "TEST-1", "--preserve-branch", **env)
        self.assertEqual(closed.returncode, 3, closed.stderr)
        self.assertEqual(closed.stdout, b"")
        self.assertIn(cause, recorded_cause(closed.stderr))
        self.assertEqual(self.git(path, "rev-parse", "--verify", "HEAD").strip(), head.encode())
        clone = Path(self.row["clone"])
        self.assertEqual((clone / ".git/lane-host-item").read_text(), "TEST-1\n")
        self.assertEqual(self.git(clone, "rev-parse", "--verify", "refs/heads/test-1").strip(), head.encode())

    def test_legacy_close_keeps_the_lane_when_the_trusted_origin_read_fails(self):
        path, head = self.preservation_host(legacy=True)
        self.assert_preservation_refused(path, head, b"cause=remote-unreadable", SSH_TEST_PRESERVE_READ_REFUSED="1")
        self.assertEqual(self.git(self.source, "rev-parse", "--verify", "refs/heads/test-1").strip(), head.encode())

    def test_legacy_close_refuses_unproved_origin_before_sending(self):
        path, head = self.preservation_host(legacy=True)
        clone = Path(self.row["clone"])
        alternate = self.root / "alternate.git"
        self.git(self.root, "init", "-q", "--bare", str(alternate))
        for key, value in (("gc.auto", "0"), ("maintenance.auto", "false")):
            self.git(alternate, "config", key, value)
        for config, value in (
            ("remote.origin.pushurl", str(alternate)),
            ("remote.origin.receivepack", "kendex-fixture-receive-pack"),
            ("protocol.file.allow", "never"),
        ):
            with self.subTest(config=config):
                self.git(path, "config", "--worktree", config, value)
                try:
                    if config == "protocol.file.allow":
                        urls = ("remote", "get-url", "--push", "--all", "origin")
                        self.assertEqual(self.git(path, *urls), self.git(clone, *urls))
                    mark = len(self.log_since(0)) if (self.root / "calls").exists() else 0
                    self.assert_preservation_refused(path, head, b"worktree-preserve-host-upgrade:")
                    self.assertEqual(self.log_since(mark).count("preservation-branch-record-push"), 0,
                                     "branch record-push ran before the legacy upgrade refusal")
                finally:
                    self.git(path, "config", "--worktree", "--unset", config)
                for origin in (alternate, self.source):
                    self.assertEqual(self.git(origin, "for-each-ref", "--format=%(objectname)", "refs/heads/test-1"), b"")

    def test_close_preservation_keeps_the_lane_and_names_the_refusal(self):
        path, head = self.preservation_host()
        clone = Path(self.row["clone"])
        alternate = self.root / "alternate.git"
        self.git(self.root, "init", "-q", "--bare", str(alternate))
        self.git(alternate, "config", "gc.auto", "0")
        self.git(alternate, "config", "maintenance.auto", "false")
        self.git(clone, "config", "extensions.worktreeConfig", "true")
        for config, value, cause in (
            ("remote.origin.pushurl", str(alternate), b"worktree-push-target-mismatch:"),
            ("remote.origin.receivepack", "kendex-fixture-receive-pack", b"worktree-push-preserve-transport-untrusted:"),
        ):
            with self.subTest(config=config):
                self.git(path, "config", "--worktree", config, value)
                self.assert_preservation_refused(path, head, cause)
                self.git(path, "config", "--worktree", "--unset", config)
                for origin in (alternate, self.source):
                    self.assertEqual(self.git(origin, "for-each-ref", "--format=%(objectname)", "refs/heads/test-1"), b"")

        self.git(path, "checkout", "--detach", head)
        self.assert_preservation_refused(path, head, b"orch-runtime: preserve-branch-mismatch")
        self.git(path, "checkout", "test-1")
        diverged = self.commit_in_tree(self.source, "other", "a different branch tip\n")
        self.git(self.source, "update-ref", "refs/heads/test-1", diverged)
        self.assert_preservation_refused(path, head, b"worktree-push-ref-rejected:")
        self.assertEqual(self.git(self.source, "rev-parse", "--verify", "refs/heads/test-1").strip(), diverged.encode())

    def preservation_fleet(self, path, host, *, viewer=True):
        fleet = self.root / "workflow-state-oversee.json"
        lane = dict(item="TEST-1", status="stopped", sandbox="standing", harness="claude", kind="ssh",
                    host=str(host), mail_root=str(path), session_since="2026-01-29T15:00:00Z",
                    touched=[], viewer=viewer)
        fleet.write_text(json.dumps(dict(lanes=[lane], intents=[], fleet_log=[])))
        clone = Path(self.row["clone"])
        env = {**self.env, "LANE_MAIL_CLI": str(clone / ".agents/skills/mailbox/scripts/lane-mail"),
               "TMUX": str(self.root / "tmux.sock")}
        return fleet, env

    def preservation_op(self, **fields):
        request = dict(op="close-owned-resources", item="TEST-1", **fields)
        return [str(self.runtime_binary()), "op", "--fleet", "--state-dir", str(self.root),
                "--effect-exit", "--request-json", json.dumps(request)]

    def guarded_preservation_host(self, oversized, *, earlier=0, warnings=(), report=None):
        self.env = {key: value for key, value in self.env.items() if not key.startswith("COMMIT_GUARDS_")}
        path, _ = self.preservation_host()
        clone = Path(self.row["clone"])
        with (path / "kendex.settings.toml").open("a") as settings:
            settings.write('COMMIT_GUARDS_CHECKS = "byte-ceiling"\nCOMMIT_GUARDS_BYTE_CEILING_KB = "1"\n')
        files = [(Path(f"large-{number:02}.bin"), 2048) for number in range(earlier)]
        files.append((oversized, 2048))
        files.extend((warning, 1000) for warning in warnings)
        for name, size in files:
            (path / name).parent.mkdir(parents=True, exist_ok=True)
            (path / name).write_bytes(b"\0" * size)
        self.git(path, "add", "--", "kendex.settings.toml", *(str(name) for name, _ in files))
        self.git(path, "commit", "-qm", "add oversized artifacts")
        guard = shlex.quote(str(PACKAGE.parent / "commit-guards/scripts/pre-push"))
        hook = (f'#!/bin/sh\nexec {guard} "$@"\n' if report is None else
                f'#!/bin/bash\nset -o pipefail\n{guard} "$@" 2>&1 | tee {shlex.quote(str(report))} >&2\n')
        self.executable(clone / ".git/hooks/pre-push", hook)
        return path

    def test_a_guard_refusal_keeps_the_disk_and_can_give_way_to_a_keep_close(self):
        last = Path(*[f"z-{number}-{'x' * 107}" for number in range(6)], "oversized.bin")
        path = self.guarded_preservation_host(last, earlier=30)
        clone = Path(self.row["clone"])
        head = self.git(path, "rev-parse", "HEAD")

        # Commit-guards' final file error comes after more rows than
        # fit the provider refusal. Git invokes the installed hook on push.
        guard_error = f"byte-ceiling: oversized={last}:2048:2:1".encode()
        reply = self.call("close", "--item", "TEST-1", "--preserve-branch")
        cause = recorded_cause(reply.stderr)
        self.assertEqual(reply.returncode, 3, reply.stderr)
        self.assertEqual(reply.stdout, b"")
        self.assertIn(guard_error, cause, reply.stderr)
        self.assertNotIn(b"byte-ceiling: oversized=large-00.bin", cause)
        self.assertLessEqual(len(cause), 2048)

        fleet, env = self.preservation_fleet(path, self.script)

        def close(**fields):
            result = subprocess.run(self.preservation_op(**fields),
                                    cwd=self.root, env=env, capture_output=True, timeout=60)
            return result, json.loads(fleet.read_text())

        held, state = close()
        self.assertEqual(held.returncode, 75, (held.stdout, held.stderr))
        full = state["intents"][0]
        self.assertNotIn("owner", full)
        retried, state = close()
        self.assertEqual(retried.returncode, 75, (retried.stdout, retried.stderr))
        self.assertEqual(state["intents"][0]["id"], full["id"])
        full = state["intents"][0]
        self.assertIn(guard_error.decode(), full["observation"]["cause"])
        self.assertNotIn("owner", full)
        kept, state = close(no_landing=dict(reason="restart-recovery", source="overseer", interrupt=False))
        self.assertEqual(kept.returncode, 0, (kept.stdout, kept.stderr))
        full, keep = state["intents"]
        self.assertEqual(full["outcome"], "failed")
        self.assertEqual(full["observation"]["superseded_by"], keep["id"])
        self.assertEqual(keep["outcome"], "confirmed")
        self.assertEqual(state["lanes"][0]["status"], "stopped")
        self.assertEqual(state["lanes"][0]["sandbox"], "standing")
        self.assertEqual(self.git(path, "rev-parse", "HEAD"), head)
        self.assertEqual(self.git(path, "status", "--porcelain"), b"")
        self.assertEqual((clone / ".git/lane-host-item").read_text(), "TEST-1\n")
        self.assertEqual(self.git(self.source, "for-each-ref", "--format=%(objectname)", "refs/heads/test-1"), b"")

    def test_a_guard_error_wider_than_the_refusal_keeps_both_ends(self):
        last = Path(*[f"z-{number:02}-{'é' * 55}" for number in range(20)], "oversized.bin")
        report = self.root / "pre-push-output"
        path = self.guarded_preservation_host(last, report=report)
        fleet, env = self.preservation_fleet(path, self.script)
        held = subprocess.run(self.preservation_op(), cwd=self.root, env=env,
                              capture_output=True, timeout=60)
        self.assertEqual(held.returncode, 75, (held.stdout, held.stderr))
        guard_error = f"byte-ceiling: oversized={last}:2048:2:1".encode()
        self.assertGreater(len(guard_error), 2048)
        self.assertIn(guard_error, report.read_bytes())
        cause = json.loads(fleet.read_text())["intents"][0]["observation"]["cause"]
        self.assertLessEqual(len(cause.encode()), 2048)
        head, elision, tail = cause.partition(" … ")
        self.assertTrue(elision, cause)
        self.assertIn("byte-ceiling: oversized=z-00-", head)
        self.assertIn("/oversized.bin:2048:2:1", tail)
        self.assertNotIn("\uFFFD", head + tail)
        self.assertTrue(path.is_dir())

    def test_guard_warnings_cannot_displace_the_oversized_error(self):
        oversized = Path(*[f"m-{number:02}-{'é' * 55}" for number in range(20)], "oversized.bin")
        later = Path(*[f"z-{number:02}-{'x' * 110}" for number in range(15)], "near.bin")
        earlier = Path("a-near.bin")
        report = self.root / "pre-push-output"
        path = self.guarded_preservation_host(oversized, warnings=(earlier, later), report=report)

        reply = self.call("close", "--item", "TEST-1", "--preserve-branch")
        self.assertEqual((reply.returncode, reply.stdout), (3, b""), reply.stderr)
        hook_output = report.read_bytes().splitlines()
        error = f"byte-ceiling: oversized={oversized}:2048:2:1".encode()
        warning_before = f"byte-ceiling: near-ceiling={earlier}:1000:1024:97".encode()
        warning_after = f"byte-ceiling: near-ceiling={later}:1000:1024:97".encode()
        self.assertGreater(len(error), 2048)
        self.assertLess(hook_output.index(warning_before), hook_output.index(error))
        self.assertLess(hook_output.index(error), hook_output.index(warning_after))

        cause = recorded_cause(reply.stderr)
        self.assertLessEqual(len(cause), 2048)
        head, elision, tail = cause.decode().partition(" … ")
        self.assertTrue(elision, cause)
        self.assertIn("byte-ceiling: oversized=m-00-", head)
        self.assertIn("/oversized.bin:2048:2:1", tail)
        self.assertTrue(path.is_dir())

    def test_an_interrupted_preservation_retry_cannot_give_way_to_a_keep_close(self):
        path, head = self.preservation_host()
        clone = Path(self.row["clone"])
        entered = self.root / "guard-entered"
        release = self.root / "guard-release"
        finished = self.root / "provider-finished"
        os.mkfifo(release)
        self.executable(clone / ".git/hooks/pre-push", f'''#!/bin/bash
if [[ "${{SSH_TEST_INTERRUPT_PRESERVE:-}}" == yes ]]; then
  printf ready > {shlex.quote(str(entered))}
  read -r -t 45 decision < {shlex.quote(str(release))}
  [[ "$decision" == allow ]] && exit 0
fi
printf 'pre-push: result=2\\n' >&2
exit 2
''')
        # Keep the fixture provider's output open after the runtime dies, so
        # it can finish the real SSH close and acknowledge when it has exited.
        provider = self.root / "observed-provider"
        script = shlex.quote(str(self.script))
        self.executable(provider, f'''#!/bin/sh
if [ "${{SSH_TEST_INTERRUPT_PRESERVE:-}}" = yes ] && [ "$1" = close ]; then
  {script} "$@" > {shlex.quote(str(self.root / "retry-provider.log"))} 2>&1
  status=$?
  printf '%s\\n' "$status" > {shlex.quote(str(finished))}
  exit "$status"
fi
if [ "${{SSH_TEST_NO_PRESERVE:-}}" = yes ] && [ "$1" = capabilities ]; then
  {script} "$@" | sed -e 's/^preserve-branch=verb[[:space:]]//' -e 's/[[:space:]]preserve-branch=verb//'
  exit
fi
exec {script} "$@"
''')
        fleet, env = self.preservation_fleet(path, provider, viewer=False)
        held = subprocess.run(self.preservation_op(), cwd=self.root, env=env, capture_output=True, timeout=60)
        self.assertEqual(held.returncode, 75, (held.stdout, held.stderr))
        held_intent = json.loads(fleet.read_text())["intents"][0]
        self.assertNotIn("owner", held_intent)

        descriptor = os.open(release, os.O_RDWR | os.O_NONBLOCK)
        retry = subprocess.Popen(self.preservation_op(), cwd=self.root,
                                 env={**env, "SSH_TEST_INTERRUPT_PRESERVE": "yes"},
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            deadline = monotonic() + 25
            while not entered.exists():
                self.assertIsNone(retry.poll(), "the full retry exited before invoking pre-push")
                self.assertLess(monotonic(), deadline, "the pre-push hook did not acknowledge entry")
                time.sleep(0.01)
            outdated = self.preservation_op()
            outdated[-1] = json.dumps(dict(op="record-outcome", intent_id=held_intent["id"],
                                           outcome="unconfirmed", observation=dict(reconcile="close")))
            stale = subprocess.run(outdated, cwd=self.root, env=env, capture_output=True, timeout=20)
            self.assertEqual(stale.returncode, 1, (stale.stdout, stale.stderr))
            self.assertEqual(json.loads(stale.stdout)["refusal"]["key"], "intent-open")
            retry.kill()
            retry.wait(timeout=10)
            reconciled = subprocess.run([str(self.runtime_binary()), "reconcile", "--fleet", "--state-dir", str(self.root)],
                                        cwd=self.root, env=env, capture_output=True, timeout=20)
            self.assertEqual(reconciled.returncode, 0, (reconciled.stdout, reconciled.stderr))
            refused = subprocess.run(self.preservation_op(), cwd=self.root,
                                     env={**env, "SSH_TEST_NO_PRESERVE": "yes"},
                                     capture_output=True, timeout=20)
            self.assertEqual(refused.returncode, 75, (refused.stdout, refused.stderr))
            failures = json.loads(fleet.read_text())["intents"][0]["observation"]["close_failures"]
            self.assertIn("host-preserve-branch-unsupported", failures["preserve"]["cause"])
            self.assertEqual(failures["provider-close"]["host_close"], "unanswered")
            kept = subprocess.run(self.preservation_op(no_landing=dict(reason="restart-recovery", source="overseer")),
                                  cwd=self.root, env=env, capture_output=True, timeout=20)
            self.assertFalse(finished.exists(), "the provider exited before the keep was judged")
            self.assertEqual(self.git(path, "rev-parse", "HEAD").strip(), head.encode())
        finally:
            os.write(descriptor, b"allow\n")
            deadline = monotonic() + 20
            while entered.exists() and monotonic() < deadline:
                if finished.exists() and finished.stat().st_size:
                    break
                time.sleep(0.01)
            os.close(descriptor)
            if retry.poll() is None:
                retry.kill()
                retry.wait(timeout=10)
        self.assertEqual(finished.read_text().strip(), "0", (self.root / "retry-provider.log").read_text())
        self.assertFalse(path.exists(), "the released provider still had the power to tear down")
        self.assertEqual(kept.returncode, 1, (kept.stdout, kept.stderr))
        self.assertEqual(json.loads(kept.stdout)["refusal"]["key"], "close-kind-differs")
        self.assertEqual(len(json.loads(fleet.read_text())["intents"]), 1)

    def archive_root_contract(self, expected, **env):
        _, worktree = self.seed_hosted_checkout()
        record = worktree / "tmp/return.json"
        record.parent.mkdir(exist_ok=True)
        record.write_bytes(b'"archive-root-record"\n')
        closed = self.call("close", "--item", "TEST-1", **env)
        self.assertEqual(closed.returncode, 0, closed.stderr)
        archive = Path(closed.stdout.decode().strip().removeprefix("kept="))
        if not archive.is_absolute():
            archive = self.root / archive
        self.assertEqual(archive.parent, expected / "repo/TEST-1")
        self.assertEqual(archive.parent.stat().st_mode & 0o777, 0o700)
        self.assertEqual(archive.stat().st_mode & 0o777, 0o600)
        with tarfile.open(archive) as saved:
            self.assertEqual(saved.extractfile(str(record).lstrip("/")).read(), b'"archive-root-record"\n')
        self.assertFalse(worktree.exists())

    def unplaced_close(self):
        _, worktree = self.seed_hosted_checkout()
        record = worktree / "tmp/return.json"
        record.parent.mkdir(exist_ok=True)
        record.write_bytes(b'"unplaced-record"\n')
        closed = self.call("close", "--item", "TEST-1")
        self.assertEqual(closed.returncode, 0, closed.stderr)
        self.assertEqual(closed.stdout, b"")
        self.assertFalse(worktree.exists())

    def test_close_reads_the_local_archive_root(self):
        self.env.pop("ORCH_ARCHIVE_ROOT")
        for source in ("settings", "private", "environment", "unplaced"):
            with self.subTest(source=source):
                self.row["clone"] = str(self.root / source)
                self.inventory.write_text(json.dumps([self.row]))
                settings = self.root / "kendex.settings.toml"
                private = self.root / ".env.local"
                settings.unlink(missing_ok=True)
                private.unlink(missing_ok=True)
                folder = self.root / (source + " archives")
                env = {}
                if source == "unplaced":
                    # No root set anywhere: the close keeps no copy.
                    self.unplaced_close()
                    continue
                settings.write_text(f'[env]\nORCH_ARCHIVE_ROOT = "{folder}"\n')
                if source in ("private", "environment"):
                    private.write_text(f'ORCH_ARCHIVE_ROOT="{folder}-private"\n')
                    folder = Path(str(folder) + "-private")
                if source == "environment":
                    folder = self.root / (source + " environment")
                    env["ORCH_ARCHIVE_ROOT"] = str(folder)
                self.archive_root_contract(folder, **env)

    def test_control_close_ignoring_the_archive_root_fails_its_contract(self):
        original = self.script.read_text()
        rule = 'directory = Path(placed) / suffix'
        self.assertEqual(original.count(rule), 1)
        self.script.write_text(original.replace(rule, 'directory = Path(os.environ["HOME"]) / "ignored" / suffix'))
        with self.assertRaises(AssertionError):
            self.archive_root_contract(self.root / "configured", ORCH_ARCHIVE_ROOT=str(self.root / "configured"))

    def archive_root_read_refusal(self, setting=None):
        # The settings file's value alone: the caller's environment outranks it.
        self.env.pop("ORCH_ARCHIVE_ROOT", None)
        _, worktree = self.seed_hosted_checkout()
        record = worktree / "tmp/return.json"
        record.parent.mkdir(exist_ok=True)
        record.write_text("keep")
        value = "[]" if setting is None else json.dumps(setting)
        (self.root / "kendex.settings.toml").write_text(f'[env]\nORCH_ARCHIVE_ROOT = {value}\n')
        closed = self.call("close", "--item", "TEST-1")
        self.assertEqual(closed.returncode, 1, closed.stderr)
        self.assertEqual(record.read_text(), "keep")
        self.assertTrue((Path(self.row["clone"]) / ".git/lane-host-item").is_file())
        self.assertEqual(closed.stdout, b"")

    def test_close_keeps_records_when_archive_settings_cannot_be_read(self):
        self.archive_root_read_refusal()

    def test_close_refuses_unsafe_archive_roots(self):
        for name, setting in (("relative", "archives"), ("tilde", "~/archives"),
                              ("state", str(self.root / "tmp/archives"))):
            with self.subTest(setting=setting):
                self.row["clone"] = str(self.root / name)
                self.inventory.write_text(json.dumps([self.row]))
                self.archive_root_read_refusal(setting)

    def test_close_refuses_archives_in_the_controller_linked_worktree(self):
        self.prepare_controller()
        for args in (("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "controller", "--allow-empty"),
                     ("worktree", "add", "-q", "--detach", str(self.root / "controller-lane"))):
            subprocess.run([self.env["REAL_GIT"], "-C", str(self.root), *args],
                           env=self.git_env, check=True, capture_output=True)
        self.archive_root_read_refusal(str(self.root / "controller-lane/archives"))

    def test_control_close_ignoring_the_archive_setting_failure_removes_records(self):
        original = self.script.read_text()
        rule = '        raise SystemExit(root.returncode if root.returncode > 0 else 1)'
        self.assertEqual(original.count(rule), 1)
        fallback = json.dumps({"result": {"root": str(self.root / "control-archive")}}).encode()
        self.script.write_text(original.replace(rule, f'        root.stdout = {fallback!r}'))
        with self.assertRaises(AssertionError):
            self.archive_root_read_refusal()
        self.assertFalse(Path(self.row["clone"] + "-worktree").exists())

    def test_archive_settings_require_local_bash(self):
        namespace = runpy.run_path(str(self.script))
        for control in (False, True):
            with self.subTest(control=control):
                source = self.script.read_text()
                rule = '    if bash is None:\n        raise FileNotFoundError(2, "Bash is required to read archive settings", "bash")\n'
                self.assertEqual(source.count(rule), 1)
                if control:
                    self.script.write_text(source.replace(rule, ""))
                    namespace = runpy.run_path(str(self.script))
                with mock.patch.dict(os.environ, self.env, clear=True), \
                     mock.patch.object(namespace["shutil"], "which", return_value=None), \
                     mock.patch.dict(namespace["archive_tmp"].__globals__, remote=lambda *args: subprocess.CompletedProcess([], 0, b"archive")):
                    if control:
                        with self.assertRaises(TypeError):
                            namespace["archive_tmp"](self.row, "TEST-1", "unused")
                    else:
                        with self.assertRaises(FileNotFoundError) as caught:
                            namespace["archive_tmp"](self.row, "TEST-1", "unused")
                        self.assertEqual(caught.exception.filename, "bash")
                self.assertFalse((self.root / "fleet/archive").exists())

    def test_archive_failures_preserve_remote_records(self):
        for failure in ("tar", "storage"):
            with self.subTest(failure=failure):
                self.row["clone"] = str(self.root / failure)
                self.inventory.write_text(json.dumps([self.row]))
                self.assertEqual(self.create().returncode, 0)
                worktree = Path(self.row["clone"] + "-worktree")
                (worktree / "tmp").mkdir(exist_ok=True)
                record = worktree / "tmp/return.json"
                record.write_text("keep")
                env = {}
                if failure == "tar":
                    self.executable(self.bin / "tar", '#!/usr/bin/env bash\nexit 23\n')
                else:
                    blocked = self.root / "storage-blocked"
                    blocked.write_text("file")
                    env["ORCH_ARCHIVE_ROOT"] = str(blocked)
                closed = self.call("close", "--item", "TEST-1", **env)
                self.assertEqual(closed.returncode, {"tar": 23, "storage": 1}[failure], closed.stderr)
                self.assertTrue(record.exists())
                self.assertTrue((Path(self.row["clone"]) / ".git/lane-host-item").exists())
                self.assertEqual(closed.stdout, b"")
                if failure == "storage":
                    self.assertIn(b"archive-write-failed path=", closed.stderr)
                (self.bin / "tar").unlink(missing_ok=True)

    def test_inventory_refusals(self):
        cases = [
            ("inventory-fields", [{**self.row, "target": "bad\nvalue"}]),
            ("inventory-duplicate", [self.row, self.row]),
            ("inventory-path", [{**self.row, "clone": "relative"}]),
            ("inventory-repo", [self.row, {**self.row, "item": "TEST-2", "repo": "owner/other", "clone": "/other"}]),
        ]
        for key, rows in cases:
            with self.subTest(key=key):
                self.inventory.write_text(json.dumps(rows))
                result = self.call("list")
                self.assertEqual(result.returncode, 2)
                self.assertIn((key + " path=" + str(self.inventory)).encode(), result.stderr)
                self.assertFalse((self.root / "calls").exists())

    def test_control_inventory_guard(self):
        original = self.script.read_text()
        fragment = ('if len({r["item"] for r in rows}) != len(rows) '
                    'or len({(r["target"], r["clone"]) for r in static}) != len(static):')
        self.assertEqual(original.count(fragment), 1)
        self.assertFalse(self.script.is_symlink())
        self.script.write_text(original.replace(fragment, 'if False:'))
        self.inventory.write_text(json.dumps([self.row, self.row]))
        result = self.call("list")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(result.stdout.splitlines()), 2)

    def test_failures_stop_preparation(self):
        for overrides, code in (({"SSH_TEST_FAIL": "255"}, 255), ({"SSH_TEST_CLONE_FAIL": "23"}, 23)):
            with self.subTest(overrides=overrides):
                result = self.create(**overrides)
                self.assertEqual(result.returncode, code)
                self.assertEqual(result.stdout, b"")
                self.assertFalse(Path(self.row["clone"] + "-worktree").exists())

    def test_control_dirty_guard_removal_turns_refusal_red(self):
        self.assertEqual(self.create().returncode, 0)
        path = Path(self.row["clone"]) / "untracked"
        path.write_text("keep")
        original = self.script.read_text()
        fragment = 'if test -n "$dirty"; then'
        self.assertEqual(original.count(fragment), 1)
        self.script.write_text(original.replace(fragment, 'if false; then'))
        result = self.call("close", "--item", "TEST-1")
        self.assertNotEqual(result.returncode, 3)

    def validation_fixture(self):
        clone = Path(self.row["clone"])
        self.inventory.write_text(json.dumps([{**self.row, "item": "validation"}]))
        self.copy_tree(PACKAGE.parent / "mailbox/scripts", self.root / "mailbox/scripts")
        source = self._source
        source.mkdir()
        self.executable(source / ".agents/skills/github/scripts/git-https-auth", "#!/bin/sh\nexec git \"$@\"\n")

        def git(*args):
            return subprocess.check_output([self.env["REAL_GIT"], *args], cwd=source, env=self.git_env).decode().strip()

        git("init", "-q")
        git("config", "gc.auto", "0")
        git("config", "maintenance.auto", "false")
        git("add", ".")
        git("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "seed")
        git("clone", "-q", str(source), str(clone))
        git("-C", str(clone), "config", "gc.auto", "0")
        git("-C", str(clone), "config", "maintenance.auto", "false")
        source.joinpath("run").mkdir()
        origin = git("rev-parse", "HEAD")
        git("remote", "add", "origin", str(clone))
        git("fetch", "-q", "origin")
        args = ["--commit", origin, "--source", str(source),
                "--run-dir", str(source / "run"), "--into", str(self.root / "result")]
        return clone / "tmp/validate-host/TEST-1", args

    def validation_command(self, name, *args):
        return [str(self.script), "validate", "--item", "TEST-1", "--run-id", name, *args]

    def validation(self, name, *args, **env):
        return subprocess.run(self.validation_command(name, *args), cwd=self.root,
                              env={**self.env, **env}, capture_output=True, timeout=15)

    def test_validation_stop_prevents_prepare_already_in_flight(self):
        units, args = self.validation_fixture()
        entered = self.root / "preparing"
        release = self.root / "release"
        os.mkfifo(release)
        descriptor = os.open(release, os.O_RDWR | os.O_NONBLOCK)
        self.executable(self.bin / "git", '''#!/usr/bin/env bash
set -euo pipefail
if [[ "$3" == rev-list ]]; then
    : > "$PREPARE_ENTERED"
    read -r _ < "$PREPARE_RELEASE"
fi
exec "$REAL_GIT" "$@"
''')
        env = {**self.env, "PREPARE_ENTERED": str(entered), "PREPARE_RELEASE": str(release)}
        with subprocess.Popen(self.validation_command("held", *args), cwd=self.root, env=env,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True) as held:
            try:
                deadline = monotonic() + 10
                while not entered.exists():
                    self.assertIsNone(held.poll(), "prepare exited before acknowledging the gate")
                    self.assertLess(monotonic(), deadline, "prepare did not reach the gate")
                    time.sleep(0.01)
                stop = self.validation("held", "--stop")
                self.assertEqual(stop.returncode, 0, stop.stderr)
                self.assertEqual(stop.stdout, b"host=lane.example stopped item=TEST-1 run-id=held\n")
                os.write(descriptor, b"continue\n")
                _, stderr = held.communicate(timeout=15)
            finally:
                os.close(descriptor)
                if held.poll() is None:
                    os.killpg(held.pid, signal.SIGKILL)
                    held.communicate(timeout=10)
        self.assertFalse((units / "held").exists(), stderr)
        self.assertEqual(held.returncode, 4, stderr)

    def test_validation_stop_retries_partial_worktree_removal(self):
        units, args = self.validation_fixture()
        prepared = self.validation("old", *args)
        self.assertEqual(prepared.returncode, 3, prepared.stderr)
        old = units / "old"
        self.executable(self.bin / "git", '''#!/usr/bin/env bash
set -euo pipefail
if [[ "${DENY_REMOVE:-}" == yes && "$3" == worktree && "$4" == remove ]]; then
    mv -- "${!#}" "$REMOVED_TREE"
    printf 'remove-injected\n' >&2
    exit 1
fi
exec "$REAL_GIT" "$@"
''')
        removed_tree = self.root / "removed-tree"
        refused = self.validation("old", "--stop", DENY_REMOVE="yes", REMOVED_TREE=str(removed_tree))
        self.assertTrue(removed_tree.is_dir(), refused.stderr)
        self.assertTrue(old.is_dir(), refused.stderr)
        self.assertNotEqual(refused.returncode, 0, refused.stderr)
        self.assertEqual(refused.stdout, b"", refused.stderr)
        recovered = self.validation("old", "--stop")
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        self.assertFalse(old.exists())
        registrations = subprocess.check_output(
            [self.env["REAL_GIT"], "-C", self.row["clone"], "worktree", "list", "--porcelain"], env=self.git_env)
        self.assertNotIn(os.fsencode(old / "tree"), registrations)

    def test_validation_prepare_recovers_a_unit_marked_by_a_lost_waiter(self):
        units, args = self.validation_fixture()
        prepared = self.validation("old", *args)
        self.assertEqual(prepared.returncode, 3, prepared.stderr)
        old = units / "old"
        # The retired cleanup waiter wrote this mark before doing any removal.
        (old / "stopping").touch()
        prepared = self.validation("new", *args)
        self.assertEqual(prepared.returncode, 3, prepared.stderr)
        self.assertTrue((units / "new/tree/.git").is_file(), prepared.stderr)
        self.assertFalse(old.exists(), prepared.stderr)

    def test_validation_stop_keeps_sources_after_setup_is_signalled(self):
        units, args = self.validation_fixture()
        prepared = self.validation("old", *args)
        self.assertEqual(prepared.returncode, 3, prepared.stderr)
        tree = units / "old/tree"
        # Setup can die with a detached build's claim still on disk and no
        # stdout line reporting where it is.
        self.executable(tree / ".agents/skills/orch/scripts/setup", '''#!/usr/bin/env bash
set -euo pipefail
ln -s active-build "$TEST_CLAIM"
kill -KILL "$$"
''')
        claim = self.root / "cold-build.lock"
        failed = self.validation("old", *args, TEST_CLAIM=str(claim))
        self.assertEqual(failed.returncode, 1, failed.stderr)
        self.assertTrue(claim.is_symlink(), failed.stderr)

        stopped = self.validation("old", "--stop")
        self.assertEqual((stopped.returncode, stopped.stdout), (1, b""), stopped.stderr)
        self.assertIn(b"cause=lane-host-ssh: validate-build-unconfirmed ", stopped.stderr)
        self.assertTrue((tree / ".git").is_file())

    def test_worker_inventory_refuses_without_crossing_static_transport(self):
        disabled = {**self.row, "item": "TEST-2", "mode": "worker", "target": "worker.example"}
        validation = {**disabled, "item": "validation"}
        overseer = {**disabled, "item": "overseer"}
        self.inventory.write_text(json.dumps([self.row, disabled, validation, overseer]))

        def provider(*args, data=b""):
            return subprocess.run([self.script, *args], env=self.env, input=data,
                                  cwd=self.root, capture_output=True, timeout=10)

        for verb, arguments in {
            "create": ["--item", "TEST-2", "--repo", "owner/repo", "--account", str(self.account),
                       "--harness", "claude"],
            "status": ["--item", "TEST-2", "--harness", "claude"],
            "stop": ["--item", "TEST-2", "--harness", "claude"],
            "close": ["--item", "TEST-2"],
            "cat": ["--item", "TEST-2", "/probe"],
            "put": ["--item", "TEST-2", "/probe"],
            "append": ["--item", "TEST-2", "/probe"],
            "touch": ["--item", "TEST-2"],
            "validate": ["--item", "TEST-2", "--run-id", "probe", "--stop"],
            "peer-append": ["--item", "overseer", "--repo", "/probe"],
        }.items():
            with self.subTest(verb=verb):
                answer = provider(verb, *arguments)
                self.assertEqual(answer.returncode, 1, answer.stderr)
                self.assertEqual(recorded_cause(answer.stderr).split()[1], b"worker-mode-disabled")
                self.assertEqual(answer.stdout, b"")
        log = Path(self.env["SSH_TEST_LOG"])
        self.assertFalse(log.exists())
        public = self.root / "static-probe"
        public.write_bytes(b"static fixture")
        batch = [{"item": "TEST-2", "path": str(public)}, {"item": "TEST-1", "path": str(public)}]
        reads = provider("read-many", data=json.dumps(batch).encode())
        self.assertEqual(reads.returncode, 0, reads.stderr)
        refused, static = json.loads(reads.stdout)
        self.assertEqual((refused["status"], refused["data"]), (1, ""))
        self.assertEqual(refused["error"].split()[1], "worker-mode-disabled")
        self.assertEqual((static["status"], base64.b64decode(static["data"])), (0, b"static fixture"))
        listing = provider("list")
        self.assertEqual(listing.returncode, 0, listing.stderr)
        self.assertEqual(listing.stdout.split(b"\t", 1)[0], b"owner/repo/TEST-1")
        calls = log.read_text().splitlines()
        self.assertEqual(sum(line.startswith("-T ") for line in calls), 2)
        self.assertFalse(any("worker.example" in line for line in calls))

    def worker_command(self, verb, item="TEST-1", assignment="first", git=None, runtime=None,
                       uid=None, image=None, bwrap=None):
        pool = self.root / "worker-pool"
        pool.mkdir(mode=0o700, exist_ok=True)
        command = [
            sys.executable, PACKAGE / "scripts/lane-host-worker", "--root", pool,
            "--uid", str(os.getuid() if uid is None else uid), "--repo", "owner/repo",
            "--git", git or self.env["REAL_GIT"],
            "--agent-runtime", runtime or self.agent_runtime_binary(),
            verb, "--item", item, "--assignment", assignment,
        ]
        if image is not None:
            command.extend(["--image", image])
        if bwrap is not None:
            command.extend(["--bwrap", bwrap])
        return command

    def worker_call(self, verb, **options):
        return subprocess.run(self.worker_command(verb, **options), env=self.env, cwd=self.root,
                              capture_output=True, timeout=35)

    def worker_answer(self, *args, **kwargs):
        answer = self.worker_call(*args, **kwargs)
        self.assertEqual(answer.returncode, 0, answer.stderr)
        return json.loads(answer.stdout)

    def test_worker_assignment_bootstrap_retries_and_owns_exclusive_git_metadata(self):
        marker = self.root / "bootstrap-fail"
        marker.touch()
        git = self.bin / "worker-git"
        self.executable(git, f"""#!/bin/sh
if [ "$1" = remote ] && [ -f {shlex.quote(str(marker))} ]; then exit 47; fi
exec {shlex.quote(self.env["REAL_GIT"])} "$@"
""")
        wrong_uid = self.worker_call("create", uid=os.getuid() + 1)
        self.assertEqual(recorded_cause(wrong_uid.stderr).split()[1], b"worker-uid-mismatch")
        partial = self.worker_call("create", git=git)
        self.assertEqual(partial.returncode, 1, partial.stderr)
        self.assertEqual(recorded_cause(partial.stderr).split()[1], b"bootstrap-origin-failed")
        first = self.worker_answer("status")
        self.assertEqual(first["state"], "preparing")
        self.assertTrue((Path(first["checkout"]) / ".git").is_dir())
        conflict = self.worker_call("create", assignment="second")
        self.assertEqual(recorded_cause(conflict.stderr).split()[1], b"assignment-mismatch")
        marker.unlink()
        first = self.worker_answer("create", git=git)
        self.assertEqual(first["state"], "prepared")
        self.assertEqual(self.worker_answer("create"), first)
        sibling = self.worker_answer("create", item="TEST-2", assignment="second")
        a_git = Path(first["checkout"]) / ".git"
        b_git = Path(sibling["checkout"]) / ".git"
        self.assertFalse(a_git.samefile(b_git))
        self.assertFalse((a_git / "objects").samefile(b_git / "objects"))
        for path in (a_git, b_git):
            origin = subprocess.check_output([self.env["REAL_GIT"], "--git-dir", path,
                                              "config", "remote.origin.url"], text=True)
            self.assertEqual(origin.strip(), "https://github.com/owner/repo.git")
        self.assertEqual(self.worker_answer("close")["state"], "closed")
        self.assertFalse(a_git.exists())
        self.assertTrue(b_git.exists())
        self.assertEqual(self.worker_answer("create", assignment="next")["state"], "prepared")
        stale = self.worker_call("close")
        self.assertEqual(recorded_cause(stale.stderr).split()[1], b"assignment-mismatch")

    def worker_process(self, assignment):
        # The fixture owns both groups and waits for the program to run,
        # which proves agent-runtime recorded its identity before the stop.
        child = subprocess.Popen([
            "/bin/sh", "-c", 'umask 077; exec "$@"', "worker-fixture",
            self.agent_runtime_binary(), "process", "lead", "--file", assignment["process"],
            "--", sys.executable, "-c", "import sys; print('ready', flush=True); sys.stdin.read()",
        ], env=self.env, cwd=assignment["checkout"], start_new_session=True,
           stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

        def reap():
            if child.poll() is None:
                child.stdin.close()
                child.wait(timeout=10)
            for stream in (child.stdin, child.stdout, child.stderr):
                stream.close()

        self.addCleanup(reap)
        self.assertTrue(select.select([child.stdout], [], [], 10)[0], "worker group did not start")
        self.assertEqual(child.stdout.readline(), b"ready\n")
        return child

    def test_worker_close_retains_unproved_stop_and_uses_the_record_without_checkout(self):
        first = self.worker_answer("create")
        sibling = self.worker_answer("create", item="TEST-2", assignment="sibling")
        child = self.worker_process(first)
        other_child = self.worker_process(sibling)
        self.assertEqual(self.worker_answer("status")["state"], "running")
        process = Path(first["process"])
        recorded = process.read_bytes()
        try:
            process.write_text("invalid process record fixture")
            malformed = self.worker_call("status")
            self.assertEqual(malformed.returncode, 1)
            self.assertIn(b"record-shape", malformed.stderr)
            self.assertNotIn(b"invalid process record fixture", malformed.stderr)
        finally:
            process.write_bytes(recorded)
        shutil.rmtree(first["checkout"])
        bad_runtime = self.bin / "bad-runtime"
        self.executable(bad_runtime, """#!/bin/sh
case $2 in
  group) echo '{"protocol":"agent-runtime-v1","ok":true,"result":{"reading":"unreadable","cause":"stat-read"}}';;
  stop) echo '{"protocol":"agent-runtime-v1","ok":true,"result":{"stop":{"outcome":"unreadable","cause":"proc-unreadable"}}}';;
esac
echo 'fixture raw diagnostic' >&2
""")
        status = self.worker_call("status", runtime=bad_runtime)
        self.assertEqual(status.returncode, 1)
        self.assertIn(b"process-group-unconfirmed cause=stat-read", status.stderr)
        self.assertNotIn(b"fixture raw diagnostic", status.stderr)
        refused = self.worker_call("close", runtime=bad_runtime)
        self.assertEqual(refused.returncode, 1, refused.stderr)
        self.assertIn(b"process-stop-unconfirmed cause=proc-unreadable", refused.stderr)
        self.assertNotIn(b"fixture raw diagnostic", refused.stderr)
        self.assertEqual(self.worker_answer("status")["state"], "stopping")
        self.assertTrue(Path(first["process"]).exists())
        self.assertIsNone(child.poll())
        retry = self.worker_call("create")
        self.assertEqual(recorded_cause(retry.stderr).split()[1], b"assignment-stopping")
        self.assertEqual(self.worker_answer("close")["state"], "closed")
        child.wait(timeout=10)
        self.assertFalse(Path(first["process"]).exists())
        self.assertEqual(self.worker_answer("close")["state"], "absent")
        self.assertIsNone(other_child.poll())
        self.assertTrue(Path(sibling["process"]).is_file())
        self.assertTrue(Path(sibling["checkout"]).is_dir())

    def test_worker_workload_never_falls_back_to_an_unwrapped_program(self):
        assignment = self.worker_answer("create")
        probe = Path(assignment["checkout"]) / "unwrapped"
        image = self.root / "image"
        image.mkdir()
        unsupported = self.worker_command("exec", image=image, bwrap=self.root / "missing")
        answer = subprocess.run([*unsupported, "--", "/bin/sh", "-c",
                                 "printf unwrapped > \"$1\"", "probe", probe],
                                env=self.env, cwd=self.root, capture_output=True, timeout=15)
        self.assertEqual(answer.returncode, 1, answer.stderr)
        refusal = json.loads(answer.stdout)["refusal"]
        self.assertEqual(refusal["key"], "confinement-unavailable")
        self.assertEqual(dict(refusal["fields"])["cause"],
                         "worker-bwrap-unavailable" if sys.platform == "linux" else "worker-linux-required")
        self.assertFalse(probe.exists())
        self.assertFalse(Path(assignment["process"]).exists())
        self.assertEqual(self.worker_answer("status")["state"], "prepared")

    @unittest.skipUnless(hasattr(os, "pidfd_open"), "Linux process handles required")
    def test_a_gate_reports_a_contract_it_cannot_read_on_its_proof_pipe(self):
        entry = runpy.run_path(str(PACKAGE / "scripts/lane-host-worker"))
        launcher = entry["WorkerNetwork"].__new__(entry["WorkerNetwork"])
        reader, writer = os.pipe()
        try:
            contract = {"proof": {"fd": writer, "object": entry["object_identity"](os.fstat(writer))},
                        "field_from_a_newer_host": True}
            gate = subprocess.Popen([str(self.agent_runtime_binary()), "process", "worker-gate",
                                     json.dumps(contract), "--", "/bin/true"],
                                    pass_fds=(writer,), stdin=subprocess.DEVNULL,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        finally:
            os.close(writer)
        child_fd = os.pidfd_open(gate.pid)
        try:
            with self.assertRaises(entry["Refusal"]) as error:
                launcher.gate_proof(reader, child_fd, {}, time.monotonic_ns() + 30_000_000_000)
        finally:
            os.close(child_fd)
            os.close(reader)
            _, stderr = gate.communicate(timeout=30)
        # A refusal exit, not the usage exit the host would itself read as a
        # contract mismatch: the cause came from the gate's frame.
        self.assertEqual(gate.returncode, 1, stderr)
        self.assertEqual((error.exception.key, error.exception.cause),
                         ("worker-network-unavailable", "gate-contract"))

    def worker_image(self, extra=()):
        # A program lands under its path's own file name, so pass the path a name lookup gives, never its
        # resolved file: on a multicall host (uutils coreutils) every tool name resolves to one binary that
        # picks its tool from argv[0].
        image = self.root / "image"
        for name in ("bin", "dev", "proc", "run", "tmp", "workspace"):
            (image / name).mkdir(parents=True)
        programs = (Path("/bin/sh"), Path(shutil.which("readlink")), Path(self.env["REAL_GIT"]), *extra)
        for program in programs:
            shutil.copy2(program, image / "bin" / program.name)
            libraries = subprocess.run(["ldd", program], capture_output=True, text=True, timeout=10)
            if libraries.returncode and libraries.stderr.strip() != "not a dynamic executable":
                libraries.check_returncode()
            for library in re.findall(r"(/[^\s]+)\s+\(", libraries.stdout):
                target = image / library.lstrip("/")
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(library, target)
        return image

    def test_worker_fleet_grant_activation_rotation_and_seats(self):
        if sys.platform != "linux" or not all(map(shutil.which, ("setpriv", "openssl", "gh", "bwrap", "ldd"))):
            self.skipTest("worker Fleet fixture needs Linux, namespaces, Bubblewrap, ldd, OpenSSL and gh")
        wire_suite = PACKAGE.parent / "github/tests/git-https-auth.test.sh"
        environment = {
            "HOME": str(self.root),
            "PATH": os.environ["PATH"],
            "LC_ALL": "C",
            "GH_TOKEN": "fixture-ambient",
            "SSH_AUTH_SOCK": "/fixture/no-auth",
        }
        for name in ("WORKER_NAMESPACE_UNSHARE", "WORKER_NAMESPACE_SUBUID", "WORKER_NAMESPACE_SUBGID"):
            if name in os.environ:
                environment[name] = os.environ[name]
        supported = subprocess.run(["bash", wire_suite, "--wire-probe", "worker"],
                                   env=environment, capture_output=True, text=True, timeout=10)
        if supported.returncode:
            detail = supported.stderr.strip()
            self.skipTest(f"worker Fleet fixture needs a disposable publisher and worker UID mapping: {detail}")
        driver = self.root / "worker-fleet-fixture"
        self.executable(driver, f'#!/bin/sh\nexec {shlex.quote(sys.executable)} -B '
                        f'{shlex.quote(str(Path(__file__).resolve()))} --worker-fleet-fixture "$1"\n')
        proof = subprocess.run([
            "bash", wire_suite, "--wire-callback", self.root, driver, self.agent_runtime_binary(),
        ], env=environment, capture_output=True, text=True, timeout=100)
        self.assertEqual(proof.returncode, 0, proof.stdout + proof.stderr)
        self.assertIn("worker-fleet-fixture: passed", proof.stdout.splitlines())

    def test_worker_workloads_enter_before_running_and_hide_sibling_authority(self):
        bwrap = shutil.which("bwrap")
        if sys.platform != "linux" or bwrap is None or not all(map(shutil.which, ("ldd", "readlink"))):
            self.skipTest("worker namespace evidence requires Linux, Bubblewrap, ldd and readlink")
        bwrap = Path(bwrap).resolve()
        image = self.worker_image()
        first = self.worker_answer("create")
        second = self.worker_answer("create", item="TEST-2", assignment="second")
        leader = self.worker_command("exec", image=image, bwrap=bwrap)
        # A descendant keeps stdout open until it exits, even if the outer
        # wrapper has already been reaped by the time close comes back.
        child = subprocess.Popen([*leader, "--", "/bin/sh", "-c",
                                  """exec 3<&0
/bin/sh -c 'echo ready; read -r line <&3' &
wait"""], stdin=subprocess.PIPE,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=self.env)

        def reap():
            if child.poll() is None:
                child.stdin.close()
                child.wait(timeout=10)
            for stream in (child.stdin, child.stdout, child.stderr):
                stream.close()

        self.addCleanup(reap)
        self.assertTrue(select.select([child.stdout], [], [], 10)[0], "worker did not report readiness")
        if child.stdout.readline() != b"ready\n":
            child.wait(timeout=10)
            failure = child.stderr.read()
            refusal = b"Creating new namespace failed: Operation not permitted"
            if failure.startswith(b"bwrap: " + refusal):
                self.skipTest(failure.decode().strip())
            self.fail(failure)
        self.assertEqual(self.worker_answer("status")["state"], "running")

        outside = self.root / "controller-sentinel"
        outside.write_text("controller fixture")
        visible = Path(second["checkout"]) / "assigned"
        visible.write_text("assignment fixture")
        isolated = self.worker_command("exec", item="TEST-2", assignment="second",
                                       image=image, bwrap=bwrap)
        # Each command is the first code from its assignment. No credential,
        # host path or descriptor is needed to deliver its input.
        script = r"""
set -eu
test "${AGENT_RUNTIME_CONFINED:-}" = 1
test "$PWD" = /workspace
test "$XDG_RUNTIME_DIR" = /run
test -z "${GH_TOKEN:-}${SSH_AUTH_SOCK:-}${DBUS_SESSION_BUS_ADDRESS:-}"
test -f assigned
test ! -e "$1"
test ! -e "$2"
test ! -e "$3"
test ! -e "/proc/$4/status"
test ! -e "/proc/self/fd/$5"
test "$(/bin/readlink /proc/self/ns/net)" != "$6"
test "$(/bin/readlink /proc/self/ns/ipc)" != "$7"
printf '%s\n' "$8" >> passed
"""
        env = {**self.env, "GH_TOKEN": "fixture-credential",
               "SSH_AUTH_SOCK": str(outside), "DBUS_SESSION_BUS_ADDRESS": "fixture-bus"}
        # Exercise the same launch boundary for every workload producer;
        # their real production routing remains disabled in this slice.
        stages = ("setup", "dependency", "validation", "native-probe", "harness")
        with outside.open("rb") as control:
            for stage in stages:
                answer = subprocess.run([
                    *isolated, "--", "/bin/sh", "-c", script, "worker-fixture",
                    outside, first["checkout"], first["process"], str(child.pid), str(control.fileno()),
                    os.readlink("/proc/self/ns/net"), os.readlink("/proc/self/ns/ipc"), stage,
                ], env=env, cwd=self.root, pass_fds=(control.fileno(),),
                    capture_output=True, timeout=15)
                self.assertEqual(answer.returncode, 0, (stage, answer.stderr, answer.stdout))
        hook = Path(second["checkout"]) / ".git/hooks/post-commit"
        hook.parent.mkdir(exist_ok=True)
        self.executable(hook, """#!/bin/sh
set -eu
test "$AGENT_RUNTIME_CONFINED" = 1
test "$PWD" = /workspace
test -z "${GH_TOKEN:-}${SSH_AUTH_SOCK:-}"
echo git-hook >> passed
""")
        committed = subprocess.run([
            *isolated, "--", "/bin/git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "--quiet", "--allow-empty", "-m", "worker hook fixture",
        ], env=env, cwd=self.root, capture_output=True, timeout=15)
        self.assertEqual(committed.returncode, 0, committed.stderr)
        self.assertEqual((Path(second["checkout"]) / "passed").read_text().splitlines(), [*stages, "git-hook"])
        self.assertEqual(outside.read_text(), "controller fixture")
        shutil.rmtree(first["checkout"])
        self.assertEqual(self.worker_answer("close")["state"], "closed")
        child.wait(timeout=10)
        self.assertTrue(select.select([child.stdout], [], [], 10)[0], "worker descendant retained stdout")
        self.assertEqual(child.stdout.read(1), b"")
        self.assertTrue(visible.exists())

    def test_worker_close_recovers_only_its_stopped_checkout_permissions(self):
        tools = {name: shutil.which(name) for name in ("bwrap", "ldd", "readlink", "chmod")}
        if sys.platform != "linux" or not all(tools.values()):
            self.skipTest("worker checkout mode proof needs Linux, Bubblewrap, ldd, readlink and chmod")
        image = self.worker_image(extra=(Path(tools["chmod"]),))
        assignment = self.worker_answer("create")
        sibling = self.worker_answer("create", item="TEST-2", assignment="second")
        checkout = Path(assignment["checkout"])
        restricted = checkout / "restricted"
        restricted.mkdir()
        (restricted / "owned").write_text("assignment fixture")
        outside = Path(sibling["checkout"]) / "unchanged"
        outside.mkdir()
        (outside / "fixture").write_text("sibling fixture")
        outside.chmod(0o555)
        self.addCleanup(outside.chmod, 0o700)
        (restricted / "outside").symlink_to(outside, target_is_directory=True)
        called = self.worker_command("exec", image=image, bwrap=Path(tools["bwrap"]).resolve())
        changed = subprocess.run([*called, "--", "/bin/sh", "-ec",
                                  "/bin/chmod 555 restricted; /bin/chmod 755 /workspace"],
                                 env=self.env, cwd=self.root, capture_output=True, timeout=15)
        if changed.stderr.startswith(b"bwrap: Creating new namespace failed: Operation not permitted"):
            self.skipTest(changed.stderr.decode().strip())
        self.assertEqual(changed.returncode, 0, changed.stderr)
        self.assertEqual((checkout.stat().st_mode & 0o777, restricted.stat().st_mode & 0o777), (0o755, 0o555))
        bad_runtime = self.bin / "bad-runtime"
        self.executable(bad_runtime, "#!/bin/sh\nexit 1\n")
        refused = self.worker_call("close", runtime=bad_runtime)
        self.assertEqual(refused.returncode, 1, refused.stderr)
        self.assertEqual((checkout.stat().st_mode & 0o777, restricted.stat().st_mode & 0o777), (0o755, 0o555))
        self.assertEqual(self.worker_answer("close")["state"], "closed")
        self.assertFalse(checkout.exists())
        self.assertEqual(outside.stat().st_mode & 0o777, 0o555)
        self.assertEqual((outside / "fixture").read_text(), "sibling fixture")


def worker_fleet_fixture(runtime):
    """Run the installed provider with separate synthetic publisher and worker UIDs."""
    subprocess.run(["mount", "-t", "tmpfs", "-o", "mode=0755", "tmpfs", "/run"], check=True)
    fixture = Path("/run/worker-fleet-fixture")
    fixture.mkdir(mode=0o755)
    os.chmod(fixture, 0o755)
    export = fixture / "fleet-worker"
    export.mkdir()
    fleet_root = Path(os.environ["FIXTURE_RUNTIME_DIR"]) / "fleet-worker"
    subprocess.run(["mount", "--bind", fleet_root, export], check=True)
    repo = os.environ["FIXTURE_REPO"]
    directory = export / repo
    token = directory / "token"
    for path in (export, directory.parent, directory):
        path.chmod(0o755)
    token.chmod(0o644)
    sibling_export = directory.parent / "other"
    sibling_export.mkdir(mode=0o755)
    (sibling_export / "token").write_text("synthetic sibling")
    sibling_export.chmod(0o755)
    native_git = Path(shutil.which("git")).resolve()
    native_gh = Path(shutil.which("gh")).resolve()
    git_core = Path(subprocess.check_output([native_git, "--exec-path"], text=True).strip())
    http = (git_core / "git-remote-http").resolve()
    interpreter = Path("/bin/bash").resolve()
    auxiliary = tuple(Path(shutil.which(name)) for name in (
        "env", "dirname", "readlink", "mv", "ln", "unlink", "chmod", "mkdir", "unshare"))
    image = SshHostTests.worker_image(SimpleNamespace(root=fixture, env={"REAL_GIT": str(native_git)}),
                                     extra=(native_gh, http, interpreter, *auxiliary, runtime))
    # The in-image gate is the installed runtime, entered by its canonical path.
    (image / "bin" / runtime.name).rename(image / "bin/agent-runtime")
    (image / "usr/bin").mkdir(parents=True)
    (image / "usr/bin/env").symlink_to("/bin/env")
    (image / "etc").mkdir()
    shutil.copyfile("/etc/hosts", image / "etc/hosts")

    def kit(root, git, gh, helper):
        (root / "native").mkdir(parents=True)
        (root / "native/git").symlink_to(git)
        (root / "native/gh").symlink_to(gh)
        (root / "native/git-core").symlink_to(helper, target_is_directory=True)
        shutil.copytree(PACKAGE.parent / "github/scripts", root / "scripts")
        (root / "exec").mkdir()
        for name in ("git-remote-http", "git-remote-https"):
            (root / "exec" / name).symlink_to("../scripts/lane-bin/git")
        shutil.copyfile(os.environ["FIXTURE_CA_FILE"], root / "ca.pem")

    host_kit = fixture / "github"
    kit(host_kit, native_git, native_gh, git_core)
    image_kit = image / "opt/kendex/github"
    kit(image_kit, "/opt/kendex/github/native/git-image", "../native/gh-image", "../native/git-core-image")
    shutil.copy2(image / "bin" / native_git.name, image_kit / "native/git-image")
    shutil.copy2(image / "bin" / native_gh.name, image_kit / "native/gh-image")
    helpers = image_kit / "native/git-core-image"
    helpers.mkdir()
    shutil.copy2(image / "bin" / http.name, helpers / "git-remote-http")
    (helpers / "git-remote-https").symlink_to("git-remote-http")
    for root, _, files in os.walk(fixture):
        Path(root).chmod(0o755)
        for name in files:
            path = Path(root) / name
            if not path.is_symlink():
                path.chmod(0o755 if path.stat().st_mode & 0o111 else 0o644)

    entry = fixture / "lane-host-worker"
    runtime_entry = fixture / "agent-runtime"
    shutil.copy2(PACKAGE / "scripts/lane-host-worker", entry)
    shutil.copy2(runtime, runtime_entry)
    pool = fixture / "pool"
    pool.mkdir()
    os.chown(pool, 1, 1)
    pool.chmod(0o700)
    marker = pool / "entered-wrapper"
    refusing = fixture / "fixture-bwrap"
    refusing.write_text(f"#!/bin/sh\nprintf entered > {shlex.quote(str(marker))}\nexit 1\n")
    refusing.chmod(0o755)
    bwrap = Path(shutil.which("bwrap")).resolve()
    route_proof = fixture / "route-proof.json"
    worker = [shutil.which("setpriv"), "--reuid", "1", "--regid", "1", "--clear-groups"]

    def options(verb, item, grant, selected_export, seat):
        words = ["--root", pool, "--uid", "1", "--repo", repo, "--git", native_git,
                 "--agent-runtime", runtime_entry, verb, "--item", item, "--assignment", "first"]
        if grant:
            words.extend(["--fleet-export", selected_export, "--fleet-publisher-uid", "0", "--github-kit", host_kit])
        if seat is not None:
            harness, path = seat
            words.extend(["--seat-harness", harness, "--seat-dir", path])
        return words

    def command(verb, item="worker", *, grant=True, selected_export=directory, seat=None):
        return [*worker, sys.executable, entry, *options(verb, item, grant, selected_export, seat)]

    def invoke(words, *, request=None):
        return subprocess.run(words, input=request, capture_output=True, text=True, timeout=40)

    def call(*args, refused=None, **kwargs):
        result = invoke(command(*args, **kwargs))
        if refused is not None:
            assert result.returncode == 1 and result.stderr.split()[:2] == ["lane-host-worker:", refused], result
        else:
            assert result.returncode == 0, result.stderr
        return json.loads(result.stdout) if result.stdout else None

    def exec_words(item, workload, **kwargs):
        return [*command("exec", item, **kwargs), "--bwrap", refusing, "--image", image,
                "--", "/bin/bash", "-ec", workload]

    def route_words(item, workload, *, seat=None, wrapper=None):
        # The root launcher's route with Fleet's supervisor left out. The
        # forge's namespace is the network the workload joins.
        return [sys.executable, "-B", Path(__file__).resolve(), "--worker-fleet-route", entry,
                *options("exec", item, True, directory, seat), "--bwrap", wrapper or bwrap, "--image", image,
                "--worker-network", route_proof, "--", "/bin/bash", "-ec", workload]

    def refusal(result):
        # The runtime's own diagnostic shares stderr on the route.
        keyed = [line.split()[1:] for line in result.stderr.splitlines() if line.startswith("lane-host-worker: ")]
        assert result.returncode == 1 and keyed, result
        return keyed[-1]

    def wire_since(offset):
        log = Path(os.environ["FIXTURE_WIRE_LOG"])
        return [json.loads(line) for line in log.read_text().splitlines()[offset:]] if log.exists() else []

    provider = call("task-status", "seat-probe", grant=False)["provider"]
    seats = fixture / "seats" / provider
    native_seats = {
        "claude": ("CLAUDE_CONFIG_DIR", ".credentials.json"),
        "codex": ("CODEX_HOME", "auth.json"),
        "copilot": ("COPILOT_HOME", "config.json"),
        "pi": ("PI_CODING_AGENT_DIR", "auth.json"),
    }

    def enroll(harness, name, sign_in=None):
        seat = seats / harness / name
        seat.mkdir(parents=True)
        for parent in (seat.parent, seats, seats.parent):
            parent.chmod(0o755)
        auth = seat / native_seats[harness][1]
        auth.write_text(name + "\n" if sign_in is None else json.dumps(sign_in))
        os.chown(auth, 1, 1)
        auth.chmod(0o600)
        os.chown(seat, 1, 1)
        seat.chmod(0o700)
        return harness, seat

    def seat_workload(harness, name, other):
        # A fresh assignment directory holds the sign-in file alone. The
        # planted file must not reach the enrolled seat or a later assignment.
        variable, filename = native_seats[harness]
        unused = "".join("${" + key + ":-}" for key, _ in native_seats.values() if key != variable)
        return f"""
test "${variable}" = /run/kendex-seat
test -z "{unused}"
test ! -e {shlex.quote(str(other))} || {{ printf '%s\\n' 'another native seat backing is visible' >&2; exit 43; }}
shopt -s nullglob dotglob
entries=("${variable}"/*)
test "${{entries[*]}}" = "${variable}/{filename}" || {{ printf '%s\\n' "seat view carried ${{entries[*]}}" >&2; exit 44; }}
read -r current < "${variable}/{filename}"
test "$current" = {shlex.quote(name)}
printf '%s\\n' {shlex.quote(name + "-renewed")} > "${variable}/next"
mv "${variable}/next" "${variable}/{filename}"
printf planted > "${variable}/settings.json"
"""

    def closed_seat(item, seat, expected):
        assert call("close", item, seat=seat)["seat"] == {"returned": True}
        assert not (pool / f"{item}.first.seat").exists()
        assert (seat[1] / native_seats[seat[0]][1]).read_text() == expected
        assert not (seat[1] / "settings.json").exists()

    def network_port():
        import socket

        # The caller's namespace is the launcher's computer here. UID 0 owns
        # the job's network, so UID 1 has no right over it but the setting's.
        namespace = runpy.run_path(entry, run_name="lane-host-worker-fixture")["operate"].__globals__
        launcher = namespace["WorkerNetwork"].__new__(namespace["WorkerNetwork"])
        launcher.binding = {"worker_uid": 1, "worker_gid": 1, "transport_uid": 0, "transport_gid": 0}
        computer = namespace["object_identity"](os.stat("/proc/self/ns/net"))
        launcher.probe, launcher.gate = False, None
        state = fixture / "network"
        state.mkdir()
        job = state / "net"
        launcher.make_namespaces([state / "user", job])
        setting = Path("/proc/sys/net/ipv4/ip_unprivileged_port_start")
        own = setting.read_text()
        assert own.strip() != "53", own
        kernel_call = namespace["kernel_call"]

        def open_port(args, _command, _boundary):
            for kind in (socket.SOCK_DGRAM, socket.SOCK_STREAM):
                with socket.socket(socket.AF_INET, kind) as listener:
                    listener.bind(("", 53))
            os.write(args.network_grant["proof_fd"], json.dumps({"opened": os.getresuid()}).encode() + b"\n")
            os._exit(0)

        def stay(name, *words):
            return None if name == "setns" else kernel_call(name, *words)

        # case, the computer's network, the job's, how the start joins it, the
        # setting's file, the refusal
        for case, launcher.host_net, network, join, path, refused in (
            ("the computer's own network", computer, "/proc/self/ns/net", kernel_call, setting,
             "worker-port-network"),
            ("a network the start did not join", None, job, stay, setting, "worker-port-network"),
            ("a failed write", computer, job, kernel_call, fixture, f"worker-port-errno-{errno.EISDIR}"),
            ("another value reads back", computer, job, kernel_call, Path(os.devnull), "worker-port-readback"),
            ("opened", computer, job, kernel_call, setting, None),
        ):
            reader, writer = os.pipe()
            descriptors = {"net_fd": os.open(network, os.O_RDONLY), "proof_fd": writer}
            parent = os.getpid()
            with mock.patch.dict(launcher.start_worker.__globals__, operate=open_port, kernel_call=join,
                                 WORKER_PORT_SETTING=path):
                child = os.fork()
                if child == 0:
                    launcher.start_worker(SimpleNamespace(), ["job"], descriptors, {}, parent, 0)
            for fd in descriptors.values():
                os.close(fd)
            try:
                observed = namespace["worker_view_frame"](reader)
            except namespace["Refusal"] as error:
                observed = error.reply()
            os.close(reader)
            os.waitpid(child, 0)
            expected = {"opened": [1, 1, 1]} if refused is None else {
                "key": "worker-network-unavailable", "cause": refused}
            after = setting.read_text()
            assert (observed, after) == (expected, own), (case, observed, after)

    def claude_seats():
        filename = native_seats["claude"][1]
        host_pid_namespace = os.readlink("/proc/self/ns/pid")
        observed = {}
        for item in ("claude-one", "claude-two"):
            access = {"accessToken": f"fixture-{item}", "expiresAt": 2_000_000_000_000,
                      "scopes": ["user:inference"], "subscriptionType": "max", "rateLimitTier": "tier"}
            source = {"claudeAiOauth": {**access, "refreshToken": "fixture-refresh",
                                       "refreshTokenExpiresAt": 2_000_000_000_001},
                      "unrelated": "not part of the grant"}
            seat = enroll("claude", item, source)
            enrolled = seat[1] / filename
            original = enrolled.read_bytes()
            call("create", item, seat=seat)
            staged = pool / f"{item}.first.seat" / filename
            # Each act first succeeds on another file or folder of the job's
            # own, so its refusal belongs to the sign-in file's mount. Mounting,
            # remounting and unmounting need CAP_SYS_ADMIN, which both unshare
            # acts ask the kernel for: util-linux umount and mount refuse a
            # non-root caller themselves.
            result = invoke(route_words(item, f"""
test "$CLAUDE_CONFIG_DIR" = /run/kendex-seat
test ! -e {shlex.quote(str(enrolled))}
test ! -e {shlex.quote(str(pool))}
sign_in="$CLAUDE_CONFIG_DIR/{filename}"
other="$CLAUDE_CONFIG_DIR/another"
before=$(<"$sign_in")
append() {{ printf x >> "$1"; }}
empty() {{ printf '' > "$1"; }}
open() {{ chmod 600 "$1"; }}
drop() {{ unlink "$1"; }}
move() {{ mv "$1" "$1-moved"; }}
replace() {{ printf x > "$CLAUDE_CONFIG_DIR/next"; mv -f "$CLAUDE_CONFIG_DIR/next" "$1"; }}
link() {{ ln "$1" "$1-linked"; }}
link_out() {{ ln "$1" "/workspace/${{1##*/}}-linked"; }}
refused() {{
    local code=0
    "$@" 2>/dev/null || code=$?
    if test "$code" = 0 || test "$code" -ge 126; then printf '%s\n' "$* ended $code" >&2; exit 41; fi
}}
for act in append empty open drop move replace link; do
    printf x > "$other"
    "$act" "$other"
    refused "$act" "$sign_in"
done
printf x > /workspace/own
link_out /workspace/own
refused link_out "$sign_in"
mkdir /run/plain
mv /run/plain /run/moved
refused mv "$CLAUDE_CONFIG_DIR" /run/seat-moved
refused unshare --mount readlink /proc/self/ns/mnt
refused unshare --user --map-root-user --mount readlink /proc/self/ns/mnt
test "$(<"$sign_in")" = "$before"
refused append "$sign_in"
readlink /proc/self/ns/pid
""", seat=seat))
            observed[item] = (seat, enrolled, original, staged, access, result)

        # The same unshare gives the same UID its own namespaces outside the box.
        unboxed = invoke([*worker, image / "bin/unshare", "--user", "--map-root-user", "--mount", "/bin/true"])
        assert unboxed.returncode == 0, unboxed
        assert not os.path.samefile(observed["claude-one"][3], observed["claude-two"][3])
        failures = {}
        for item, (seat, enrolled, original, staged, access, result) in observed.items():
            projected = json.loads(staged.read_bytes())
            mode = staged.stat().st_mode & 0o777
            # A host-side replacement models a changed view without trusting
            # a credential write from inside the worker.
            replacement = staged.with_name("replacement")
            replacement.write_text('{"fixture":"changed after launch"}\n')
            os.chown(replacement, 1, 1)
            replacement.chmod(0o600)
            replacement.replace(staged)
            closed = call("close", item, seat=seat)
            failures[item] = [
                name for name, passed in (
                    ("access-only", projected == {"claudeAiOauth": access}),
                    (f"sign-in-kept {result.stderr}", result.returncode == 0 and mode == 0o400),
                    ("private-pid", result.stdout.strip().startswith("pid:[")
                     and result.stdout.strip() != host_pid_namespace),
                    ("no-write-back", enrolled.read_bytes() == original),
                    ("closed", closed["state"] == "closed" and closed.get("seat") == {
                        "returned": False, "cause": "write-back-disabled"} and not any(pool.glob(f"{item}.*"))),
                ) if not passed
            ]
        assert not any(failures.values()), failures

        # An assignment from before the settings folder holds a staged folder
        # alone. The oldest provider also recorded its full copy's digest.
        for item, recorded in (("claude-legacy", True), ("claude-before", False)):
            seat = enroll("claude", item)
            enrolled = seat[1] / filename
            original = enrolled.read_bytes()
            call("create", item, seat=seat)
            staged = pool / f"{item}.first.seat"
            staged.mkdir(mode=0o700)
            os.chown(staged, 1, 1)
            shutil.copy2(enrolled, staged / filename)
            os.chown(staged / filename, 1, 1)
            if recorded:
                record_path = pool / f"{item}.json"
                record = json.loads(record_path.read_bytes())
                record["seat"]["sign_in"] = {"name": filename, "sha256": hashlib.sha256(original).hexdigest()}
                record_path.write_text(json.dumps(record))
                assert refusal(invoke(route_words(item, "exit 0", seat=seat))) == \
                    ["worker-seat-untrusted", "cause=seat-view-legacy"]
            closed = call("close", item, seat=seat)
            assert (closed["state"], closed["seat"]) == (
                "closed", {"returned": False, "cause": "write-back-disabled"}), (item, closed)
            assert enrolled.read_bytes() == original and not any(pool.glob(f"{item}.*")), item

        relaunched = "claude-relaunched"
        seat = enroll("claude", relaunched)
        enrolled = seat[1] / filename
        staged = pool / f"{relaunched}.first.seat"
        settings = pool / f"{relaunched}.first.settings"
        point = settings / filename

        def renew(token, expires=2_000_000_000_000):
            renewed = enrolled.with_name("renewed")
            renewed.write_text(json.dumps({"claudeAiOauth": {
                "accessToken": token, "expiresAt": expires, "refreshToken": "fixture-refresh"}}))
            os.chown(renewed, 1, 1)
            renewed.chmod(0o600)
            renewed.replace(enrolled)

        def staged_token():
            assert os.listdir(staged) == [filename] and not staged.with_name(f"{staged.name}-stage").exists()
            return json.loads((staged / filename).read_bytes())["claudeAiOauth"]["accessToken"]

        settings.mkdir()
        call("create", relaunched, seat=seat, refused="assignment-path-occupied")
        settings.rmdir()
        call("create", relaunched, seat=seat)
        unrelated = pool / "unrelated"
        unrelated.write_text("unrelated")
        os.chown(unrelated, 1, 1)

        def plant_stage():
            # What a killed start leaves: its stage with an unfinished copy.
            stage = staged.with_name(f"{staged.name}-stage")
            stage.mkdir(mode=0o700)
            os.chown(stage, 1, 1)
            (stage / ".sign-in.1.tmp").touch()

        def plant_link():
            point.unlink()
            point.symlink_to(unrelated)

        def plant_file():
            point.unlink()
            point.write_text("planted")
            os.chown(point, 1, 1)

        # Each start reads what the earlier ones wrote and the newly staged
        # token, whatever stands where the sign-in file binds.
        earlier = ""
        for token, plant in (("fixture-first", None), ("fixture-leftover", plant_stage),
                             ("fixture-link", plant_link), ("fixture-file", plant_file)):
            renew(token)
            if plant is not None:
                plant()
            launched = invoke(route_words(relaunched, f"""
conversation="$CLAUDE_CONFIG_DIR/projects/conversation.jsonl"
mkdir -p "$CLAUDE_CONFIG_DIR/projects"
earlier=
if test -f "$conversation"; then earlier=$(<"$conversation"); fi
test "$earlier" = {shlex.quote(earlier)} || {{ printf '%s\n' "read $earlier" >&2; exit 44; }}
printf '%s,' {token} >> "$conversation"
sign_in=$(<"$CLAUDE_CONFIG_DIR/{filename}")
case "$sign_in" in *'"{token}"'*) ;; *) exit 45 ;; esac
ln -sfn {shlex.quote(str(unrelated))} "$CLAUDE_CONFIG_DIR/elsewhere"
""", seat=seat))
            assert launched.returncode == 0, (token, launched)
            earlier += token + ","
            assert staged_token() == token
            assert not point.is_symlink() and point.read_bytes() == b"", token
            assert unrelated.read_text() == "unrelated", token

        # The in-view check pins the sign-in file too, not only the folder.
        swapping = fixture / "swapping-bwrap"
        swapping.write_text(f"""#!/bin/sh
printf swapped > {shlex.quote(str(staged / "next"))}
mv -f {shlex.quote(str(staged / "next"))} {shlex.quote(str(staged / filename))}
exec {shlex.quote(str(bwrap))} "$@"
""")
        swapping.chmod(0o755)
        swapped = invoke(route_words(relaunched, "exit 0", seat=seat, wrapper=swapping))
        assert refusal(swapped) == ["worker-network-unavailable", "cause=view-identity"], swapped

        # A folder at the sign-in file's name, then a link in place of the
        # settings folder.
        point.unlink()
        point.mkdir()
        refused = refusal(invoke(route_words(relaunched, "exit 0", seat=seat)))
        assert refused == ["worker-seat-untrusted", "cause=seat-view"], refused
        point.rmdir()
        kept = settings.with_name("kept-settings")
        settings.rename(kept)
        settings.symlink_to(kept)
        refused = refusal(invoke(route_words(relaunched, "exit 0", seat=seat)))
        assert refused == ["worker-seat-untrusted", "cause=seat-view"], refused
        settings.unlink()
        kept.rename(settings)

        # A refused staging keeps the folder the last start staged.
        renew("fixture-ended", 1_000)
        refused = refusal(invoke(route_words(relaunched, "exit 0", seat=seat)))
        assert refused == ["worker-seat-untrusted", "cause=sign-in-expired"], refused
        assert staged_token() == "fixture-file"

        # A start killed while it replaced the staged folder leaves its stage
        # and the settings folder, where the job removed its own permissions.
        original, names = enrolled.read_bytes(), sorted(os.listdir(seat[1]))
        shutil.rmtree(staged)
        plant_stage()
        (settings / "projects").chmod(0)
        assert call("close", relaunched, seat=seat)["state"] == "closed"
        assert not any(pool.glob(f"{relaunched}.*")) and unrelated.read_text() == "unrelated"
        assert (enrolled.read_bytes(), sorted(os.listdir(seat[1]))) == (original, names)

    # Every route start joins this namespace, so its own setting reads first.
    network_port()

    # Each probe of the export path names its own cause.
    linked = fixture / "linked-export"
    linked.symlink_to(export)
    for selected, writable, cause in (
        (directory, True, "export-writable"),
        (fixture / "absent" / repo, False, "export-missing"),
        (linked / repo, False, "export-not-canonical"),
    ):
        directory.parent.chmod(0o777 if writable else 0o755)
        refused = refusal(invoke(command("create", selected_export=selected)))
        assert refused == ["worker-github-export", f"cause={cause}"], refused
    directory.parent.chmod(0o755)
    call("create", selected_export=sibling_export, refused="worker-github-export")

    control = Path(os.environ["FIXTURE_FLEET_CASE"])
    before = len(wire_since(0))
    control.write_text("extra-repository")
    try:
        result = invoke(command("create", "extra-repository"))
    finally:
        control.unlink()
    assert result.returncode == 1 and result.stderr.split()[1:] == [
        "worker-github-probe", "cause=repository-scope-mismatch"], result
    events = wire_since(before)
    assert any(row["path"].startswith("/installation/repositories?") for row in events), events
    assert not any("service=git-upload-pack" in row["path"] for row in events), events
    assert call("status", "sibling", grant=False)["state"] == "absent"
    assert call("close", "extra-repository")["state"] == "closed"

    parent_seat = enroll("codex", "parent")
    sibling_seat = enroll("pi", "delegate")
    call("create", "wrong-seat", seat=("pi", parent_seat[1]), refused="worker-seat-enrollment")
    # A matching harness passes the seat comparison and reaches the route refusal.
    for item, harness, key in (("wrong-harness", "pi", "worker-seat-harness"),
                               ("matching-harness", "codex", "worker-mode-disabled")):
        task = [*command("task-launch", item, seat=parent_seat), "--provider", provider,
                "--bwrap", refusing, "--image", image, "--task-program", "/bin/sh"]
        request = {"harness": harness, "model": "fixture", "effort": "default", "brief": "", "inputs": []}
        answer = invoke(task, request=json.dumps(request))
        assert answer.returncode == 1 and json.loads(answer.stdout)["refusal"]["key"] == key, answer
        assert not (pool / f"{item}.json").exists() and not marker.exists()

    # A seat alone is a grant: it never launches without Fleet's route and its enrollment.
    call("create", "seat-only", grant=False, seat=sibling_seat, refused="worker-seat-arguments")
    assert not (pool / "seat-only.json").exists() and not marker.exists()

    prepared = call("create", seat=parent_seat)
    checkout = Path(prepared["checkout"])
    process = Path(prepared["process"])
    record_path = pool / "worker.json"
    record = record_path.read_bytes()
    assert (checkout / ".git/refs/remotes/origin/main").is_file()
    grant = json.loads(record)["github"]
    assert grant["inode"] == directory.stat().st_ino and "token" not in grant
    assert set(json.loads(record)["seat"]) == {"path", "harness", "device", "inode"}
    assert call("status", seat=parent_seat)["state"] == "prepared"

    # Without Fleet's qualified route, a bound launch never reaches the runtime.
    for enrolled in (True, False):
        execution = invoke(exec_words("worker", "exit 0", grant=enrolled, seat=parent_seat if enrolled else None))
        assert refusal(execution) == ["worker-mode-disabled"], execution
    assert record_path.read_bytes() == record and not process.exists() and not marker.exists()

    # The image resolves its kit's links: a host-only exec-path link is incomplete there.
    helper_link = image_kit / "native/git-core"
    helper_link.unlink()
    helper_link.symlink_to(git_core, target_is_directory=True)
    try:
        assert refusal(invoke(route_words("worker", ": > entered", seat=parent_seat))) == ["worker-github-kit"]
    finally:
        helper_link.unlink()
        helper_link.symlink_to("../native/git-core-image", target_is_directory=True)
    assert not process.exists() and not (checkout / "entered").exists()

    script = ": > entered\ngit config gc.auto 0\ngit config maintenance.auto false\n" + \
        seat_workload("codex", "parent", sibling_seat[1]) + f"""
test "$ORCH_LANE_GH_REPO" = {shlex.quote(repo)}
test -z "${{GH_TOKEN:-}}${{GITHUB_TOKEN:-}}${{SSH_AUTH_SOCK:-}}"
test ! -e {shlex.quote(str(sibling_export / "token"))}
test ! -e {shlex.quote(str(pool))}
read_only=
while read -r mount_id parent_id device source point options rest; do
    if test "$point" = /run/kendex-fleet; then
        case ",$options," in *,ro,*) read_only=yes ;; esac
    fi
done </proc/self/mountinfo
test "$read_only" = yes || {{ printf '%s\\n' 'Fleet export mount was not read-only' >&2; exit 42; }}
if (printf forbidden > /run/kendex-fleet/token) 2>/dev/null; then exit 41; fi
git checkout -q -b feature origin/main
for generation in first second; do
    git -c user.name=Fixture -c user.email=fixture@example.invalid commit -q --allow-empty -m "$generation"
    git push -q origin feature
    gh api installation/repositories --silent
    test "$(gh pr view 17 --repo "$ORCH_LANE_GH_REPO" --json headRefOid --jq .headRefOid)" = "$(git rev-parse HEAD)"
    gh run rerun 88 --repo "$ORCH_LANE_GH_REPO" --failed >/dev/null
    gh api "repos/$ORCH_LANE_GH_REPO/actions/runs/88/logs" --silent
    printf '%s\\n' "$generation"
    read -r continue_work
done
"""
    child = subprocess.Popen(route_words("worker", script, seat=parent_seat), cwd=pool, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                             env={"PATH": os.defpath, "LC_ALL": "C"})
    try:
        def read_generation(name):
            assert select.select([child.stdout], [], [], 20)[0], name
            observed_line = child.stdout.readline().strip()
            if observed_line != name:
                child.wait(timeout=10)
                raise AssertionError((name, observed_line, child.stderr.read()))

        read_generation("first")
        assert (checkout / "entered").exists()
        call("create", "duplicate-seat", seat=parent_seat, refused="worker-seat-in-use")
        claude_seats()
        for harness in ("copilot", "pi"):
            sibling = sibling_seat if harness == "pi" else enroll(harness, harness)
            name = sibling[1].name
            call("create", harness, seat=sibling)
            ran = invoke(route_words(harness, seat_workload(harness, name, parent_seat[1]), seat=sibling))
            assert ran.returncode == 0, ran
            closed_seat(harness, sibling, name + "-renewed\n")
        successor = directory / "next"
        successor.write_text("ghs_fixture_second")
        successor.chmod(0o644)
        successor.replace(token)
        child.stdin.write("rotate\n")
        child.stdin.flush()
        read_generation("second")

        shutil.rmtree(checkout)
        closed_seat("worker", parent_seat, "parent-renewed\n")
        assert child.wait(timeout=10) != 0
        assert token.read_text() == "ghs_fixture_second"
        assert not record_path.exists() and not process.exists()
    finally:
        if child.poll() is None:
            child.stdin.close()
            child.wait(timeout=10)
        for stream in (child.stdin, child.stdout, child.stderr):
            stream.close()

    # A later assignment starts from the refreshed sign-in file and nothing else.
    call("create", "reuse", seat=parent_seat)
    ran = invoke(route_words("reuse", seat_workload("codex", "parent-renewed", sibling_seat[1]), seat=parent_seat))
    assert ran.returncode == 0, ran
    closed_seat("reuse", parent_seat, "parent-renewed-renewed\n")

    unsigned = enroll("claude", "unsigned")
    credential = unsigned[1] / ".credentials.json"
    credential.unlink()
    call("create", "unsigned", seat=unsigned)
    for cause in ("sign-in-missing", "sign-in-untrusted"):
        assert refusal(invoke(route_words("unsigned", "exit 0", seat=unsigned))) == \
            ["worker-seat-untrusted", f"cause={cause}"]
        if not credential.is_symlink():
            credential.symlink_to(parent_seat[1] / "auth.json")
    assert "seat" not in call("close", "unsigned", seat=unsigned)
    assert credential.is_symlink()

    call("create", "seat-replacement", seat=parent_seat)
    original_seat = parent_seat[1].with_name("prior-parent")
    parent_seat[1].rename(original_seat)
    enroll("codex", "parent")
    assert refusal(invoke(route_words("seat-replacement", "exit 0", seat=parent_seat))) == \
        ["worker-seat-untrusted", "cause=seat-replaced"]
    call("close", "seat-replacement", seat=parent_seat)
    assert (original_seat / "auth.json").read_text() == "parent-renewed-renewed\n"
    assert (parent_seat[1] / "auth.json").read_text() == "parent\n"

    def host_refresh():
        # The harness on the host renews the enrolled file by atomic replacement.
        renewed = parent_seat[1] / "auth.json.next"
        renewed.write_text("host-renewed\n")
        os.chown(renewed, 1, 1)
        renewed.chmod(0o600)
        renewed.replace(parent_seat[1] / "auth.json")

    # A refused copy-back keeps the enrolled sign-in, names its cause and
    # still releases the assignment.
    for item, workload, change, cause, kept in (
        ("signed-out", 'mv "$CODEX_HOME/auth.json" "$CODEX_HOME/signed-out"', None, "sign-in-missing", "parent\n"),
        ("linked", 'mv "$CODEX_HOME/auth.json" "$CODEX_HOME/kept"\nln -s kept "$CODEX_HOME/auth.json"',
         None, "sign-in-untrusted", "parent\n"),
        ("host-refreshed", seat_workload("codex", "parent", sibling_seat[1]), host_refresh,
         "sign-in-changed", "host-renewed\n"),
    ):
        call("create", item, seat=parent_seat)
        ran = invoke(route_words(item, workload, seat=parent_seat))
        assert ran.returncode == 0, ran
        if change is not None:
            change()
        closed = call("close", item, seat=parent_seat)
        assert closed["state"] == "closed" and closed["seat"] == {"returned": False, "cause": cause}, closed
        assert not (pool / f"{item}.json").exists() and not (pool / f"{item}.first.seat").exists()
        assert (parent_seat[1] / "auth.json").read_text() == kept

    # The gate holds the view to the identity the record pins.
    replacement = call("create", "replacement")
    previous = directory.with_name("previous")
    directory.rename(previous)
    directory.mkdir(mode=0o755)
    token.write_text("ghs_fixture_second")
    token.chmod(0o644)
    replaced = invoke(route_words("replacement", ": > entered"))
    assert refusal(replaced) == ["worker-network-unavailable", "cause=view-identity"], replaced
    assert not (Path(replacement["checkout"]) / "entered").exists()
    call("close", "replacement")
    assert token.exists() and (previous / "token").exists()

    provider = call("task-status", "bound-task")["provider"]
    task = [*command("task-launch", "bound-task"), "--provider", provider,
            "--bwrap", refusing, "--image", image, "--task-program", "/bin/sh"]
    request = {"harness": "codex", "model": "fixture", "effort": "default", "brief": "", "inputs": []}
    result = invoke(task, request=json.dumps(request))
    assert result.returncode == 1 and json.loads(result.stdout)["refusal"]["key"] == "worker-mode-disabled", result
    assert call("task-status", "bound-task")["state"] == "absent"
    assert not any(pool.glob("bound-task*")) and not marker.exists()

    records = wire_since(0)
    for generation in ("first", "second"):
        paths = {row["path"] for row in records if row["generation"] == generation}
        assert "/owner/service.git/git-receive-pack" in paths
        assert "/installation/repositories" in paths
        assert "/graphql" in paths
        assert "/repos/owner/service/actions/runs/88/rerun-failed-jobs" in paths
    redirected = [row["generation"] for row in records if row["path"] == "/signed-log"]
    assert redirected == ["none", "none"]
    print("worker-fleet-fixture: passed")


def worker_fleet_route(entry, words):
    """Run lane-host-worker's own worker hand, network contract and release
    around the real runtime and in-image gate. Fleet's supervisor, transport
    and qualification files stay out: the caller's namespace is the network."""
    namespace = runpy.run_path(entry, run_name="lane-host-worker-fixture")["main"].__globals__
    identity = namespace["object_identity"]

    class Route(namespace["WorkerNetwork"]):
        def __init__(self, args):
            self.probe, self.probe_program, self.gate = False, None, "/bin/agent-runtime"
            self.binding = {"assignment": args.assignment.lower(), "policy": "fixture", "image": "fixture",
                            "launcher": "fixture", "worker_uid": 1, "worker_gid": 1,
                            "transport_uid": 2, "transport_gid": 2}
            self.proof_path = args.worker_network
            # The caller's namespace stands for the job's network, and
            # network_port proves the comparison with the computer's own.
            self.host_net = None
            self.entered = args.root / f"{args.item.lower()}.{args.assignment.lower()}.checkout/entered"

        def run(self, args, command):
            descriptors = {name: os.open(f"/proc/self/ns/{kind}", os.O_RDONLY)
                           for name, kind in (("net_fd", "net"), ("user_fd", "user"))}
            identities = {"netns": identity(os.fstat(descriptors["net_fd"])),
                          "userns": identity(os.fstat(descriptors["user_fd"]))}
            proof_read, descriptors["proof_fd"] = os.pipe()
            descriptors["release_fd"], release_write = os.pipe()
            deadline = time.monotonic_ns() + namespace["NETWORK_TIMEOUT"] * 1_000_000_000
            proof_object = identity(os.fstat(proof_read))
            parent = os.getpid()
            child = os.fork()
            if child == 0:
                self.start_worker(args, command, descriptors, proof_object, parent, deadline)
            os.close(descriptors["proof_fd"])
            os.close(descriptors["release_fd"])
            child_fd = os.pidfd_open(child)
            try:
                self.gate_proof(proof_read, child_fd, identities, deadline)
                if self.entered.exists():
                    raise AssertionError("the workload ran before release")
                with os.fdopen(release_write, "wb", buffering=0) as release:
                    release.write(namespace["NETWORK_RELEASE"])
                _, status = os.waitpid(child, 0)
                child = None
                if (namespace["process_poll"](proof_read, timeout=0)
                        and namespace["worker_view_frame"](proof_read, allow_eof=True) is not None):
                    raise namespace["network_refusal"]("view-unconfirmed")
                return os.waitstatus_to_exitcode(status)
            finally:
                if child is not None:
                    os.kill(child, signal.SIGKILL)
                    os.waitpid(child, 0)

    namespace["WorkerNetwork"] = Route
    sys.argv = [entry, *words]
    namespace["main"]()


def run_isolated_ssh_case(method):
    output = io.StringIO()
    result = unittest.TestResult()
    test = SshHostTests(method)
    with redirect_stdout(output), redirect_stderr(output):
        test.run(result)

    # The parent reports against the method, so carry each subtest ID in its detail.
    def describe(details):
        return [detail if row is test else f"{row.id()}: {detail}" for row, detail in details]

    return (output.getvalue(), describe(result.skipped), describe(result.failures),
            describe(result.errors), describe(result.expectedFailures), bool(result.unexpectedSuccesses))


class ParallelSshCases(unittest.TestSuite):
    def run(self, result, debug=False):
        cases = list(self)
        if debug or not cases or not all(type(test) is SshHostTests for test in cases):
            return super().run(result, debug)
        # The static SSH cases use private repositories, HOME, XDG directories
        # and Unix sockets. Keep the namespace and runtime worker cases in the
        # parent with their real unittest result, including required successes.
        serial = [test for test in cases if test._testMethodName.startswith("test_worker_")]
        isolated = [test for test in cases if test not in serial]
        slots = min(4, len(os.sched_getaffinity(0)))
        if slots < 2 or not isolated:
            return super().run(result, debug)
        # On the namespace evidence route, its longer-running cases get a
        # slot while static SSH cases proceed. Otherwise finish them first.
        namespace_evidence = bool(result.pending)
        if not namespace_evidence:
            unittest.TestSuite(serial).run(result)
        with ProcessPoolExecutor(max_workers=slots - int(namespace_evidence),
                                 mp_context=multiprocessing.get_context("fork"),
                                 initializer=SshHostTests.setUpClass) as executor:
            pending = {executor.submit(run_isolated_ssh_case, test._testMethodName): test for test in isolated}
            if namespace_evidence:
                unittest.TestSuite(serial).run(result)
            for finished in as_completed(pending):
                test = pending[finished]
                result.startTest(test)
                try:
                    output, skipped, failures, errors, expected, unexpected = finished.result()
                    sys.stderr.write(output)
                    for reason in skipped:
                        result.addSkip(test, reason)
                    for traces, add, exception in (
                        (failures, result.addFailure, AssertionError),
                        (errors, result.addError, RuntimeError),
                        (expected, result.addExpectedFailure, AssertionError),
                    ):
                        for trace in traces:
                            add(test, (exception, exception(trace), None))
                    if unexpected:
                        result.addUnexpectedSuccess(test)
                    if not (skipped or failures or errors or expected or unexpected):
                        result.addSuccess(test)
                except Exception:
                    result.addError(test, sys.exc_info())
                finally:
                    result.stopTest(test)
        return result


def run_required_worker_fixture(required=None, *additional, test_loader=unittest.defaultTestLoader):
    """Run the caller's unittest module and require success from the named fixtures."""
    required_tests = set(additional)
    if required is not None:
        required_tests.add(required)

    class Result(unittest.TextTestResult):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            self.pending = required_tests.copy()

        def addSuccess(self, test):
            super().addSuccess(test)
            self.pending.discard(test)

    class Runner(unittest.TextTestRunner):
        resultclass = Result

    result = unittest.main(testRunner=Runner, testLoader=test_loader, exit=False).result
    for test in sorted(result.pending, key=unittest.TestCase.id):
        print(f"required worker namespace fixture did not pass: {test.id()}", file=sys.stderr)
    raise SystemExit(not (result.wasSuccessful() and not result.pending))


def run_ssh_suite():
    required = ()
    if os.environ.get("WORKER_NAMESPACE_EVIDENCE_SUITE") == "skills/orch/tests/lane-host-ssh.sh":
        required = (
            SshHostTests("test_worker_workloads_enter_before_running_and_hide_sibling_authority"),
            SshHostTests("test_worker_fleet_grant_activation_rotation_and_seats"),
        )

    loader = unittest.TestLoader()
    # Named cases and unittest options other than verbosity keep the ordinary
    # serial runner, including failfast, buffering, and listing selected tests.
    if sys.platform == "linux" and all(arg in ("-v", "--verbose", "-q", "--quiet") for arg in sys.argv[1:]):
        loader.suiteClass = ParallelSshCases
    run_required_worker_fixture(*required, test_loader=loader)


if __name__ == "__main__":
    if len(sys.argv) > 3 and sys.argv[1] == "--worker-fleet-route":
        worker_fleet_route(sys.argv[2], sys.argv[3:])
    if len(sys.argv) == 3 and sys.argv[1] == "--worker-fleet-fixture":
        worker_fleet_fixture(Path(sys.argv[2]))
        sys.exit(0)
    run_ssh_suite()
