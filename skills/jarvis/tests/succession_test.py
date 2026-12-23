"""Succession over agent-runtime's controller record, with real tmux or a private Herdr core and the fixture harness."""
from contextlib import contextmanager
import errno
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import runpy
import shlex
import shutil
import signal
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
import session_test
from session_test import START_BRIEF, HerdrWorld, SessionContract, herdr_available, herdr_row_class
from fixtures.harness import native_launcher, USAGE_WALL
from fixtures.tmux_scope import SCOPE, reached_through_path


class SuccessionContract(SessionContract):
    def running(self):
        """The controller started on the home's first account, running, and its record."""
        self.call("start")
        self.wait(reason="new-no-record")
        return self.controller()

    def succeed(self, **kwargs):
        argv = [str(session_test.SCRIPT), "succeed", "--home", str(self.home)]
        if kwargs.get("account_walled"):
            argv.append("--account-walled")
        if kwargs.get("exited"):
            argv.append("--exited")
        before = kwargs.get("usage_wall")
        if before:
            argv += ["--usage-wall", before["session_id"], self.watch_key(before)]
            if kwargs.get("reset_passed"):
                argv.append("--reset-passed")
            if "resume_cursor" in kwargs:
                argv += ["--resume-cursor", str(kwargs["resume_cursor"])]
        stopped = kwargs.get("provider_stop")
        if stopped:
            argv += ["--provider-stop", stopped["session_id"], self.watch_key(stopped)]
            if kwargs.get("episode"):
                argv += ["--since", str(kwargs["episode"]["since"]), "--last", str(kwargs["episode"]["last"])]
        result = subprocess.run(argv, env=self.env, capture_output=True, text=True, timeout=300)
        self.stderr = result.stderr
        try:
            output, recovery = result.stdout, None
            if before or stopped:
                fields = json.loads(output)
                recovery = {key: fields.pop(key) for key in ("wall_recovery", "wall_resume", "provider_recovery",
                                                             "episode") if key in fields}
                output = json.dumps(fields)
            answer = session_test.validate(output, result.returncode, "succeed")
            if recovery is not None:
                answer.update(recovery)
        except (AssertionError, ValueError):
            self.fail("succeed exit=" + str(result.returncode) + " answered " + result.stdout + result.stderr
                      + "\n" + self.diagnostics())
        return answer, result.returncode

    def handed_over(self, before):
        """The controller after the hand-over from `before` settles."""
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            answer, _ = self.call("status")
            controller = self.controller()
            if answer["state"] == "running" and controller.get("generation") != before.get("generation"):
                return controller
            time.sleep(0.2)
        self.fail("the hand-over did not settle\n" + self.diagnostics())

    def sign_out(self, account):
        self.fixture["unsigned"].append(str(account))
        self.write_fixture()

    def test_a_context_succession_keeps_the_account_and_retires_the_predecessor_after_its_proof(self):
        # The failure it stops: a hand-over that leaves the home without a
        # controller, ends the predecessor before the successor proved
        # itself, changes the account a context mark keeps, or drops the
        # Jarvis seat and with it Jarvis's own succession.
        before = self.running()
        handoff = self.home / "state/handoff.md"
        contents = handoff.read_text()
        predecessor = self.started()[-1]
        brief = self.root / "brief.md"
        brief.write_text("Watch the release.\n")
        self.assertEqual(self.call("update-brief", brief=brief)[1], 0, self.stderr)
        answer, code = self.succeed()
        self.assertEqual((answer["state"], answer["reason"], code), ("running", "new-requested", 0), self.stderr)
        after = self.handed_over(before)
        successor = self.started()[-1]
        self.assertNotEqual(successor["id"], predecessor["id"])
        self.assertEqual((after["account"], after.get("seat")), (str(self.account), "jarvis"))
        self.assertNotEqual(self.seat_of(after), self.seat_of(before))
        with self.assertRaises(ProcessLookupError):
            os.kill(predecessor["pid"], 0)
        prompts = [json.loads(line) for line in self.rows.read_text().splitlines() if "prompt" in json.loads(line)]
        self.assertEqual([row["prompt"] for row in prompts if row["id"] == successor["id"]],
                         [START_BRIEF + " Watch the release."], "the successor missed the updated private brief")
        self.assertEqual(handoff.read_text().partition("\n\n")[2], contents)
        self.assertEqual(list((self.home / "state/archive").glob("handoff-*.md")), [])

    def test_usage_wall_with_no_alternative_resumes_the_same_session_after_reset(self):
        scoped_tmux = reached_through_path(self.root)
        fault = self.root / "resume-fault"
        shim = Path(self.env["PATH"].split(os.pathsep)[0]) / "tmux"
        shim.write_text("#!" + sys.executable + "\n"
                        "import os, subprocess, sys\nfrom pathlib import Path\n"
                        "fault = Path(" + repr(str(fault)) + ")\n"
                        "mode = fault.read_text() if fault.exists() else ''\n"
                        "real = [" + repr(scoped_tmux) + ", *sys.argv[1:]]\n"
                        "if mode == 'paste' and 'paste-buffer' in real:\n"
                        "    real[2] = str(fault.with_name('absent.sock'))\n"
                        "if mode == 'enter' and 'send-keys' in real and real[-1] == 'Enter':\n"
                        "    subprocess.run(real, check=True)\n"
                        "    sys.exit(1)\n"
                        "os.execv(real[0], real)\n")
        shim.chmod(0o755)
        before = self.running()
        self.fixture["usage_wall_at_prompt"] = "Reach usage limit"
        self.write_fixture()
        socket, pane = before["server_socket"], before["pane"]
        sent = self.tmux_read(socket, "send-keys", "-t", pane, self.fixture["usage_wall_at_prompt"], "Enter")
        self.assertEqual(sent.returncode, 0, sent.stderr)
        deadline = time.monotonic() + 5
        while True:
            screen = self.tmux_read(socket, "capture-pane", "-p", "-t", pane)
            if USAGE_WALL.strip() in screen.stdout:
                break
            self.assertLess(time.monotonic(), deadline, screen.stdout + screen.stderr)
            time.sleep(0.02)
        self.assertEqual(len(self.started()), 1)
        prompts = self.prompts()
        answer, code = self.succeed(account_walled=True, usage_wall=before)
        self.assertEqual((answer.get("wall_recovery"), code), ("waiting", 0), self.stderr)
        self.assertEqual(self.prompts(), prompts)
        fault.write_text("paste")
        answer, code = self.succeed(account_walled=True, usage_wall=before, reset_passed=True)
        self.assertEqual((answer["reason"], code), ("handover-failed", 1), self.stderr)
        self.assertIn("paste-unsent", answer["detail"])
        self.assertEqual(self.prompts(), prompts)
        fault.write_text("enter")
        answer, code = self.succeed(account_walled=True, usage_wall=before, reset_passed=True)
        self.assertEqual((answer.get("wall_recovery"), code), ("unconfirmed", 0), self.stderr)
        cursor = answer["wall_resume"]["turns_before"]
        fault.unlink()
        deadline = time.monotonic() + 5
        while len(self.prompts()) == len(prompts):
            self.assertLess(time.monotonic(), deadline, self.diagnostics())
            time.sleep(0.02)
        answer, code = self.succeed(account_walled=True, usage_wall=before, reset_passed=True, resume_cursor=cursor)
        self.assertEqual((answer.get("wall_recovery"), code), ("confirmed", 0), self.stderr + self.diagnostics())
        self.assertEqual(self.controller()["session_id"], before["session_id"])
        self.assertEqual(len(self.started()), 1)
        self.assertEqual(len(self.prompts()), len(prompts) + 1)
        self.assertEqual(list((self.home / "state/archive").glob("handoff-*.md")), [])

    def test_a_provider_stop_resumes_the_same_session_and_keeps_its_episode(self):
        # The failure it stops: a session its provider stopped waits for a
        # person, or a repeated stop opens a new episode each time, so the
        # decision never ages it past its patience. agent-runtime's own
        # decision answers the resume inside the patience, typed into the
        # real pane of the same session.
        before = self.running()
        prompts = self.prompts()
        episode = None
        for asked in range(2):
            deadline = time.monotonic() + 30
            while True:
                answer, code = self.succeed(provider_stop=before, episode=episode)
                self.assertEqual((answer["state"], code), ("running", 0), self.stderr)
                if answer["provider_recovery"] != "busy":
                    break
                self.assertLess(time.monotonic(), deadline, self.diagnostics())
                time.sleep(0.2)
            self.assertIn(answer["provider_recovery"], ("resumed", "unconfirmed"), self.stderr)
            if episode is None:
                episode = answer["episode"]
            self.assertEqual(answer["episode"]["since"], episode["since"], answer)
            deadline = time.monotonic() + 5
            while len(self.prompts()) < len(prompts) + asked + 1:
                self.assertLess(time.monotonic(), deadline, self.diagnostics())
                time.sleep(0.02)
        self.assertEqual(self.controller()["session_id"], before["session_id"])
        self.assertEqual(len(self.started()), 1)
        self.assertEqual(len(self.prompts()), len(prompts) + 2)
        self.assertEqual(list((self.home / "state/archive").glob("handoff-*.md")), [])

    def test_a_provider_resume_reports_why_the_alternate_walk_refused_policy(self):
        before = self.running()
        policy = Path(self.env["XDG_CONFIG_HOME"]) / "kendex/account-policy.env"
        policy.parent.mkdir(parents=True, exist_ok=True)
        policy.write_text("# Accounts\nAGENT_RUNTIME_ACCOUNT_EXCLUDE = reserved\n")
        settings = self.home / "kendex.settings.toml"
        settings.write_text(settings.read_text().replace('AGENT_RUNTIME_CONTROLLER_PREFERENCE = ""',
                                                         'AGENT_RUNTIME_CONTROLLER_PREFERENCE = "codex:standard:high"'))
        lib = session_test.SKILLS / "jarvis/scripts/lib"
        spec = importlib.util.spec_from_file_location("jarvis_watch_provider", lib / "watch.py")
        watch_module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(watch_module)
        now = int(time.time())
        args = ["--provider-stop", before["session_id"], self.watch_key(before),
                "--since", str(now - 1800), "--last", str(now)]
        with patch.dict(os.environ, self.env, clear=True), patch.object(sys, "path", [str(lib), *sys.path]):
            watch = watch_module.Watch(self.home, self.env["JARVIS_TEST_BASH"],
                                       {"JARVIS_LOG_DIR": str(self.root / "watch"), "JARVIS_MAIN_HOST": ""})
            deadline = time.monotonic() + 30
            while True:
                answer = watch.recover_provider(args)
                self.assertIsInstance(answer, dict, answer)
                if answer.get("provider_recovery") != "busy":
                    break
                self.assertLess(time.monotonic(), deadline, self.diagnostics())
                time.sleep(0.2)
            watch.accept_provider(answer, args)
        self.assertEqual((answer["state"], answer["provider_recovery"], answer["provider_walk"]),
                         ("running", "resumed", "settings-invalid"), answer)
        self.assertEqual(watch.state["provider"]["since"], now - 1800)
        self.assertEqual(self.controller()["session_id"], before["session_id"])
        report = watch.log.read_text().replace(r"\u0020", " ")
        for field in (str(policy), "line=2", "cause=account-policy-assignment"):
            self.assertIn(field, report)

    def test_usage_wall_hands_over_to_a_free_account_before_reset(self):
        alternative = self.plant_account("claude-b", 20)
        before = self.running()
        handoff = self.home / "state/handoff.md"
        contents = handoff.read_text()
        answer, code = self.succeed(account_walled=True, usage_wall=before)
        self.assertEqual((answer["state"], answer["account"], code), ("running", str(alternative), 0), self.stderr)
        self.assertNotEqual(self.handed_over(before)["session_id"], before["session_id"])
        self.assertEqual(handoff.read_text().partition("\n\n")[2], contents)
        self.assertEqual(list((self.home / "state/archive").glob("handoff-*.md")), [])

    def test_usage_wall_hands_over_before_the_first_handoff(self):
        before = self.running()
        (self.home / "state/handoff.md").unlink()
        # The first successor can also hit its limit before writing a handoff.
        for name in ("claude-b", "claude-c"):
            alternative = self.plant_account(name, 5)
            answer, code = self.succeed(account_walled=True, usage_wall=before)
            self.assertEqual((answer["state"], answer["account"], code), ("running", str(alternative), 0),
                             self.stderr + self.diagnostics())
            after = self.handed_over(before)
            self.assertNotEqual(after["session_id"], before["session_id"])
            self.assert_recovery_handoff(before)
            before = after

    def assert_recovery_handoff(self, before):
        scripts = session_test.SKILLS / "jarvis/scripts"
        handoff = self.home / "state/handoff.md"
        for heading in ("State", "Sub-agents", "Instructions in force", "Progress log"):
            section = subprocess.run([scripts / "jarvis-section", handoff, heading],
                                     capture_output=True, text=True, timeout=10)
            self.assertEqual(section.returncode, 0, section.stderr)
            if heading == "State":
                # Start reads this note as the result of recovering without a handoff.
                self.assertIn("The last session wrote no handoff.", section.stdout)
                self.assertIn(before["session_id"], section.stdout)
        coverage = subprocess.run([scripts / "progress-log", "--check-coverage", "--handoff", handoff],
                                  cwd=self.home, env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual((coverage.returncode, coverage.stdout.strip()), (1, "progress-log: coverage=invalid"),
                         coverage.stderr)

    def test_planned_succession_requires_a_handoff_from_the_running_session(self):
        before = self.running()
        handoff = self.home / "state/handoff.md"
        handoff.unlink()
        for contents, cause in ((None, "handoff-missing"), (" \n", "handoff-empty")):
            with self.subTest(cause=cause):
                if contents is not None:
                    handoff.write_text(contents)
                answer, code = self.succeed()
                self.assertEqual((answer["state"], answer["reason"], answer["detail"], code),
                                 ("blocked", "record-unreadable", cause, 1), self.stderr)
                self.assertEqual(self.controller()["session_id"], before["session_id"])
                self.assertEqual(handoff.read_text() if handoff.exists() else None, contents)

    def test_planned_succession_requires_more_than_the_note_from_a_failed_recovery(self):
        alternative = self.plant_account("claude-b", 20)
        before = self.running()
        self.sign_out(alternative)
        handoff = self.home / "state/handoff.md"
        handoff.unlink()
        answer, code = self.succeed(account_walled=True, usage_wall=before)
        self.assertEqual((answer["state"], answer["reason"], code), ("failed", "handover-failed", 1), self.stderr)
        contents = handoff.read_bytes()

        answer, code = self.succeed()
        self.assertEqual((answer["state"], answer["reason"], answer["detail"], code),
                         ("blocked", "record-unreadable", "handoff-missing", 1), self.stderr)
        self.assertEqual(self.controller()["session_id"], before["session_id"])
        self.assertEqual(handoff.read_bytes(), contents)

        # A progress write makes the handoff usable even without a checked checkpoint.
        progress = subprocess.run([session_test.SKILLS / "jarvis/scripts/progress-log",
                                   "--operation", "Read queue", "--result", "No new items in the queue",
                                   "--decision", "Keep waiting", "--state-change", "none"],
                                  cwd=self.home, env=self.env, capture_output=True, text=True, timeout=10)
        self.assertEqual(progress.returncode, 0, progress.stderr)
        body = handoff.read_bytes().partition(b"\n")[2]
        answer, code = self.succeed()
        self.assertEqual((answer["state"], answer["account"], code), ("running", str(self.account), 0), self.stderr)
        self.assertNotEqual(self.handed_over(before)["session_id"], before["session_id"])
        self.assertEqual(handoff.read_bytes().partition(b"\n\n")[2], body)

    def test_resume_distinguishes_failures_before_and_after_the_child_starts(self):
        with patch.dict(os.environ, self.env | {"JARVIS_BASH": self.env["JARVIS_TEST_BASH"]}, clear=True):
            session_type = runpy.run_path(str(session_test.SKILLS / "jarvis/scripts/lib/session.py"))["Session"]
            recorded = {"account": "/accounts/a", "harness": "claude", "server_socket": "/socket",
                        "server": 1, "server_start": 2, "pane": "%3", "cwd": str(self.home),
                        "harness_pid": 4, "harness_start": "ticks:5", "session_id": "s1"}

            class Resume(session_type):
                def fleet(self):
                    return self.path.with_name("fleet.json")

                def runtime(self, *args, **kwargs):
                    if args[:2] == ("accounts", "pick"):
                        return {"exit": 0}, 0, None, ""
                    return super().runtime(*args, **kwargs)

            for phase, expected, launch_count in (("deadline", "waiting", 0), ("spawn", "waiting", 1),
                                                   ("after-spawn", "pending", 1)):
                with self.subTest(phase=phase), patch.object(subprocess, "Popen") as launch:
                    session = Resume(self.home, self.env)
                    error = OSError(errno.EAGAIN, "fixture temporarily unavailable")
                    if phase == "deadline":
                        session.deadline = time.monotonic() - 1
                    elif phase == "spawn":
                        launch.side_effect = error
                    else:
                        launch.return_value.communicate.side_effect = error
                    self.assertEqual(session.resume_wall(recorded)["wall_recovery"], expected)
                    self.assertEqual(launch.call_count, launch_count)

    def test_live_window_stays_in_front_through_handover(self):
        before = self.running()
        server = before["server_socket"]
        helper = self.tmux_read(server, "new-window", "-d", "-t", "=jarvis:", "-n", "helper", "-P", "-F",
                                "#{window_id}", self.env["JARVIS_TEST_BASH"], "--noprofile", "--norc").stdout.strip()
        self.assertTrue(helper)
        for shown in ("live", "live", "helper"):
            with self.subTest(shown=shown):
                if shown == "helper":
                    self.assertEqual(self.tmux_read(server, "select-window", "-t", helper).returncode, 0)
                answer, code = self.succeed()
                self.assertEqual((answer["state"], code), ("running", 0), self.stderr)
                after = self.handed_over(before)
                front = self.tmux_read(server, "display-message", "-p", "-t", "=jarvis:",
                                       "#{window_id}\t#{window_name}").stdout.strip()
                window = self.tmux_read(server, "display-message", "-p", "-t", after["pane"], "#{window_id}").stdout.strip()
                self.assertEqual(front, window + "\tjarvis" if shown == "live" else helper + "\thelper")
                before = after

    def test_successor_setup_readiness(self):
        policy = Path(self.env["XDG_CONFIG_HOME"]) / "kendex" / "account-policy.env"
        policy.parent.mkdir(parents=True, exist_ok=True)
        policy.write_text("")
        # A walled succession, the one the watch loop starts for a wall of
        # either kind, briefs its successor with the home's stored Start brief.
        brief = self.root / "brief.md"
        brief.write_text("Watch the release.\n")
        for runner_up in (False, True):
            with self.subTest(runner_up=runner_up):
                pending = self.plant_account("pending-" + str(runner_up), 1)
                ready = self.plant_account("ready-" + str(runner_up), 20) if runner_up else self.account
                self.call("start", brief=brief)
                self.wait()
                before = self.controller()
                config = pending / ".claude.json"
                config.write_text("{}")
                if runner_up:
                    self.plant_account("retired", 0)
                    policy.write_text("AGENT_RUNTIME_ACCOUNT_RETIRE=retired=2000-01-01\n")
                # The caller's own entry walks accounts in room order.
                answer, code = self.succeed(account_walled=True)
                if not runner_up:
                    self.assertEqual((answer["state"], code), ("failed", 1), self.stderr)
                    self.assertEqual(self.seat_of(self.controller()), self.seat_of(before))
                else:
                    self.assertEqual((answer["state"], answer["account"], code), ("running", str(ready), 0), self.stderr)
                    self.assertEqual(self.stderr.count("agent-runtime: account-retired account=retired "), 1,
                                     self.stderr)
                    notice = next(line for line in self.stderr.splitlines()
                                  if line.startswith("agent-runtime: account-retired account=retired "))
                    self.assertEqual(answer["account_notices"], [notice])
                    successor = self.started()[-1]
                    prompts = [json.loads(line) for line in self.rows.read_text().splitlines() if "prompt" in json.loads(line)]
                    self.assertEqual([row["prompt"] for row in prompts if row["id"] == successor["id"]],
                                     [START_BRIEF + " Watch the release."])
                self.assertIn("reason=harness-setup-pending", self.stderr)
                self.assertIn("fix=", self.stderr)
                self.assertEqual(config.read_text(), "{}")
                self.assertNotIn(str(pending), [row["account"] for row in self.started()])
                self.call("stop")
                self.settled()
                self.accounts.remove(str(pending))
                if runner_up:
                    self.accounts.remove(str(ready))

    def test_an_invalid_policy_names_the_file_and_line_on_handover_failure(self):
        before = self.running()
        policy = Path(self.env["XDG_CONFIG_HOME"]) / "kendex/account-policy.env"
        policy.parent.mkdir(parents=True, exist_ok=True)
        policy.write_text("# Accounts\nAGENT_RUNTIME_ACCOUNT_EXCLUDE = reserved\n")
        answer, code = self.succeed(account_walled=True, usage_wall=before)
        self.assertEqual((answer["state"], answer["reason"], code), ("failed", "handover-failed", 1), answer)
        for field in (str(policy), "line=2", "cause=account-policy-assignment"):
            self.assertIn(field, answer["detail"])
        self.assertIn("line=2", self.stderr)
        self.assertEqual(self.seat_of(self.controller()), self.seat_of(before))

    def test_an_impossible_retirement_date_names_the_winning_line_on_handover_failure(self):
        before = self.running()
        policy = Path(self.env["XDG_CONFIG_HOME"]) / "kendex/account-policy.env"
        policy.parent.mkdir(parents=True, exist_ok=True)
        policy.write_text("AGENT_RUNTIME_ACCOUNT_RETIRE=claude-a=2027-02-28\n"
                          "# Replacement date\nAGENT_RUNTIME_ACCOUNT_RETIRE=claude-a=2027-02-30\n")
        answer, code = self.succeed(account_walled=True, usage_wall=before)
        self.assertEqual((answer["state"], answer["reason"], code), ("failed", "handover-failed", 1), answer)
        for field in (str(policy), "line=3", "Use an account name or alias and a real date in name=YYYY-MM-DD form"):
            self.assertIn(field, answer["detail"])
        self.assertEqual(self.seat_of(self.controller()), self.seat_of(before))

    def test_a_successor_that_cannot_sign_in_is_passed_for_the_next_account(self):
        # Wanted outcome 2: the first successor account cannot be proved, so
        # the one command goes on to another eligible account, never needing
        # a person, and the failed account is not picked again.
        second = self.plant_account("claude-b", 20)
        before = self.running()
        self.sign_out(self.account)
        answer, code = self.succeed()
        self.assertEqual((answer["state"], answer["account"], code), ("running", str(second), 0),
                         self.stderr + self.diagnostics())
        self.assertIn("jarvis-session: successor-unproved account=" + str(self.account), self.stderr)
        after = self.handed_over(before)
        self.assertEqual((after["account"], after.get("seat")), (str(second), "jarvis"))
        self.assertEqual([row["account"] for row in self.started()], [str(self.account), str(self.account), str(second)])

    def test_an_exited_controller_whose_resume_is_refused_is_handed_to_the_next_account(self):
        # The failure it stops: a controller whose CLI exited after its
        # account signed out stays down, since Start's resume refuses that
        # account and succeed hands over only from a running controller; a
        # live controller handed over as a dead one; or a restart that drops
        # the owner's private brief from the successor.
        second = self.plant_account("claude-b", 20)
        brief = self.root / "brief.md"
        brief.write_text("Watch the release.\n")
        self.call("start", brief=brief)
        self.wait(reason="new-no-record")
        before = self.controller()
        launched = len(self.started())
        answer, code = self.succeed(exited=True)
        # A refusal names its cause in the answer's detail.
        self.assertEqual((answer["reason"], answer["detail"], code), ("record-unreadable", "controller-not-exited", 1),
                         self.stderr)
        self.assertEqual(len(self.started()), launched)
        self.sign_out(self.account)
        os.kill(self.started()[-1]["pid"], signal.SIGKILL)
        self.wait("stopped", "ended", seconds=30)
        answer = self.succeed()[0]
        self.assertEqual((answer["reason"], answer["detail"]),
                         ("record-unreadable", "controller-not-running state=stopped reason=ended"))
        self.call("start", keep_brief=True)
        self.wait("blocked", "sign-in-required")
        (self.home / "state/handoff.md").write_text(" \n")
        answer, code = self.succeed(exited=True)
        self.assertEqual((answer["state"], answer["account"], code), ("running", str(second), 0),
                         self.stderr + self.diagnostics())
        after = self.handed_over(before)
        self.assertEqual((after["account"], after.get("seat")), (str(second), "jarvis"))
        self.assert_recovery_handoff(before)
        successor = self.started()[-1]
        self.assertEqual(successor["account"], str(second))
        prompts = [json.loads(line) for line in self.rows.read_text().splitlines() if "prompt" in json.loads(line)]
        self.assertEqual([row["prompt"] for row in prompts if row["id"] == successor["id"]],
                         [START_BRIEF + " Watch the release."])

    def test_an_exited_controller_on_a_walled_account_is_handed_to_an_account_with_room(self):
        # The failure it stops: the watch loop's resume of a controller that
        # ended at its account's limit opens on that spent account and fails,
        # and nothing then moves Jarvis to an account with room.
        second = self.plant_account("claude-b", 20)
        brief = self.root / "brief.md"
        brief.write_text("Watch the release.\n")
        self.call("start", brief=brief)
        self.wait(reason="new-no-record")
        before = self.controller()
        os.kill(self.started()[-1]["pid"], signal.SIGKILL)
        self.wait("stopped", "ended", seconds=30)
        self.measure(self.account, 100)
        launched = len(self.started())
        answer, code = self.call("start", keep_brief=True)
        self.assertEqual((answer["state"], answer["reason"], code), ("blocked", "account-walled", 1), self.stderr)
        self.assertEqual(len(self.started()), launched)
        answer, code = self.succeed(exited=True)
        self.assertEqual((answer["state"], answer["account"], code), ("running", str(second), 0),
                         self.stderr + self.diagnostics())
        after = self.handed_over(before)
        self.assertEqual((after["account"], after.get("seat")), (str(second), "jarvis"))
        successor = self.started()[-1]
        self.assertEqual((successor["account"], len(self.started())), (str(second), launched + 1))
        prompts = [json.loads(line) for line in self.rows.read_text().splitlines() if "prompt" in json.loads(line)]
        self.assertEqual([row["prompt"] for row in prompts if row["id"] == successor["id"]],
                         [START_BRIEF + " Watch the release."])

    def test_with_no_account_left_the_answer_names_each_unproved_account_and_jarvis_keeps_running(self):
        # Wanted outcome 2's other half, and a walled account's refusal: with
        # no eligible account left the answer names the account and its
        # cause, and the predecessor still runs.
        before = self.running()
        answer, code = self.succeed(account_walled=True)
        self.assertEqual((answer["state"], answer["reason"], code), ("failed", "handover-failed", 1))
        self.assertEqual(answer["detail"], "No account is left to take over. Jarvis keeps running.")
        self.assertEqual(self.call("status")[0]["state"], "running")
        self.sign_out(self.account)
        answer, code = self.succeed()
        self.assertEqual((answer["state"], answer["reason"], code), ("failed", "handover-failed", 1), self.stderr)
        self.assertEqual(answer["detail"], "No account is left to take over: " + str(self.account)
                         + " (successor-not-signed-in). Jarvis keeps running.")
        status = self.call("status")[0]
        self.assertEqual((status["state"], status["account"]), ("running", str(self.account)))
        self.assertEqual(self.seat_of(self.controller()), self.seat_of(before))

    def test_failed_successor_notice_reaches_jarvis_inbox(self):
        self.running()
        self.fixture["mute"] = [str(self.account)]
        self.write_fixture()
        answer, code = self.succeed()
        self.assertEqual((answer["state"], answer["reason"], code), ("failed", "handover-failed", 1), self.stderr)

        # The detached job records the outcome before sending and marking its notice.
        deadline = time.monotonic() + 70
        while True:
            (intent,) = [row for row in json.loads(self.fleet.read_text())["intents"]
                         if row["op"] == "request-transfer"]
            self.assertEqual(intent["observation"]["note"], "successor-not-ready", intent)
            if intent["notice"]["owner"] != "owed":
                break
            self.assertLess(time.monotonic(), deadline, intent)
            time.sleep(0.1)
        self.assertEqual(intent["notice"]["owner"], "sent", intent)

        mail = session_test.SKILLS / "mailbox/scripts/lane-mail"
        for box in ("to-lane", "to-overseer"):
            with self.subTest(box=box):
                events = subprocess.run([str(mail), "events", "--item", "overseer", "--box", box],
                                        cwd=self.home, env=self.env, capture_output=True, text=True, timeout=60)
                self.assertEqual(events.returncode, 0, events.stderr)
                rows = [json.loads(line) for line in events.stdout.splitlines()[1:]]
                notices = [row for row in rows if "agent-runtime:" in row.get("text", "")]
                if box == "to-lane":
                    self.assertEqual([(row["kind"], row["source"], row["delivery_id"], row["text"]) for row in notices],
                                     [("data", "agent-runtime", intent["id"], intent["notice"]["text"])])
                else:
                    self.assertEqual(notices, [])
                    self.assertFalse(any(row.get("to") == "owner" for row in rows), rows)

    def test_an_older_unproved_entry_on_the_attempted_account_does_not_retry_it(self):
        # The failure it stops: a mark from an earlier attempt, which the
        # walk let expire, read as this attempt's, so a failure that marks
        # nothing relaunches onto the same account without end.
        before = self.running()
        fleet = json.loads(self.fleet.read_text())
        fleet["controller"]["unproved"] = [{"account": str(self.account), "note": "successor-not-ready",
                                            "cause": None, "at": "2026-01-01T00:00:00Z"}]
        self.fleet.write_text(json.dumps(fleet))
        self.fixture["asking"].append(str(self.account))
        self.write_fixture()
        answer, code = self.succeed()
        self.assertEqual((answer["state"], answer["reason"], code), ("failed", "handover-failed", 1), self.stderr)
        self.assertIn("successor-asking", answer["detail"])
        self.assertNotIn("successor-unproved", self.stderr)
        self.assertEqual([row["account"] for row in self.started()], [str(self.account)] * 2)
        self.assertEqual(self.seat_of(self.controller()), self.seat_of(before))

    def hand_started_harness(self, name, session_id, *, cwd=None, prompt=None):
        """The fixture harness a person started by hand on the home's
        account, with `prompt` as its first turn where one is named: the
        terminal, its caller's environment, and its launch row."""
        launched = len(self.started())
        argv = ["env", "CLAUDE_CONFIG_DIR=" + str(self.account), "PATH=" + self.env["PATH"],
                *(["FIXTURE_FIRST_PROMPT=" + prompt] if prompt is not None else []),
                "claude", "--session-id", session_id]
        if cwd is not None:
            argv = ["/bin/sh", "-c", 'cd "$1" && shift && exec "$@"', "fixture-cwd", str(cwd), *argv]
        hand = self.hand_started(name, argv)
        deadline = time.monotonic() + 30
        while len(self.started()) == launched and time.monotonic() < deadline:
            time.sleep(0.1)
        self.assertGreater(len(self.started()), launched, "the hand-started harness never ran\n" + self.diagnostics())
        return hand, self.started()[-1]

    def adopt(self, hand, pid, *, withhold_cwd=False):
        argv = [str(session_test.SCRIPT), "start", "--home", str(self.home), "--harness", "claude",
                "--account", str(self.account), self.ADOPT_FLAG, hand.terminal, "--adopt-pid", str(pid)]
        result = self.run_adoption(argv, hand, withhold_cwd)
        self.stderr = result.stderr
        return session_test.validate(result.stdout, result.returncode, "start", adopt=True), result.returncode

    def run_adoption(self, argv, hand, withhold_cwd):
        return subprocess.run(argv, env=hand.env, capture_output=True, text=True, timeout=300)

    def test_an_adopted_session_is_handed_to_a_managed_successor_on_the_private_server(self):
        # A session a person runs by hand becomes the home's controller: its
        # terminal is bound, the managed successor opens where a fresh start
        # opens, under the mode its first prompt stated before any turn
        # ended, never the runtime's bypass default, or unattended where the
        # home names its harness, and the person keeps every other terminal.
        # A session that stated no mode yet is refused and keeps running,
        # except on a host whose adoption finds no rows to read, where it is
        # handed over under its launch words as before the mode was read.
        (self.home / "tmp/lane-mail/overseer").mkdir(parents=True)
        if self.STAND_IN_WRITES_ROWS:
            hooks = self.root / "install/.claude/hooks"
            hooks.mkdir(parents=True)
            self.fixture["turn_end"] = [str(session_test.SKILLS / "orch/scripts/orch-runtime"), "turn-end",
                                        "--hook-dir", str(hooks)]
            self.write_fixture()
        settings = self.home / "kendex.settings.toml"
        base = settings.read_text()
        unattended = 'JARVIS_UNATTENDED_HARNESSES = "claude"\n'
        bypass_words = session_test.PERMISSION_WORDS["claude"]
        reads = self.ADOPTION_READS_ROWS
        rows = (("", "native", set(), True),
                (unattended, "bypass", bypass_words, True),
                ("", "unread" if reads else "native", None if reads else set(), False),
                (unattended, "unread" if reads else "bypass", None if reads else bypass_words, False))
        for setting, permission, words, prompted in rows:
            with self.subTest(setting=setting, prompted=prompted):
                settings.write_text(base + setting)
                try:
                    case = permission + ("-unattended" if setting else "") + ("" if prompted else "-unprompted")
                    hand, adopted = self.hand_started_harness("owner-" + case, "adopted-" + case,
                                                              prompt="first turn" if prompted else None)
                    if prompted:
                        # The stand-in writes its prompt row after the hook returned.
                        deadline = time.monotonic() + 60
                        while "first turn" not in self.prompts() and time.monotonic() < deadline:
                            time.sleep(0.1)
                        self.assertIn("first turn", self.prompts(), self.diagnostics())
                    if not self.STAND_IN_WRITES_ROWS:
                        self.plant_rows(hand, adopted["id"], prompted)
                    answer, code = self.adopt(hand, adopted["pid"], withhold_cwd=True)
                    if permission == "unread":
                        self.assertEqual((answer["state"], answer["reason"], code), ("failed", "handover-failed", 1),
                                         self.stderr + json.dumps(answer))
                        self.assertIn("permission-unread", answer["detail"])
                        os.kill(adopted["pid"], 0)
                        self.assertTrue(hand.unrelated())
                        continue
                    self.assertEqual(answer["state"], "running", self.stderr + json.dumps(answer) + self.diagnostics())
                    deadline = time.monotonic() + 120
                    while time.monotonic() < deadline:
                        status = self.call("status")[0]
                        # Pane ids repeat across servers: a terminal is its server's and its own.
                        terminal = status["terminal"] or {}
                        if status["state"] == "running" and (terminal.get("server"), terminal.get("pane")) != (
                                hand.server, hand.terminal):
                            break
                        time.sleep(0.2)
                    else:
                        self.fail("the adoption did not settle\n" + self.diagnostics())
                    self.assertEqual(status["terminal"]["server"], self.home_terminal()[0])
                    controller = self.controller()
                    self.assertEqual((controller.get("seat"), controller.get("permission")), ("jarvis", permission))
                    successor = self.started()[-1]
                    self.assertNotEqual(successor["pid"], adopted["pid"])
                    self.assertEqual(set(successor["argv"]) & session_test.ANY_PERMISSION_WORD, words, successor["argv"])
                    with self.assertRaises(ProcessLookupError):
                        os.kill(adopted["pid"], 0)
                    self.assertTrue(hand.unrelated())
                finally:
                    # Each row adopts into a home with no running controller.
                    self.call("stop")
                    self.settled()

    # The stand-in's turn ends write its session rows where the host keys
    # them by terminal. A tmux row is written only under one harness process
    # in the pane, and the stand-in is two: the native launcher and its
    # python3 child.
    STAND_IN_WRITES_ROWS = False
    # A pane adoption names no directory: the rows are found from the
    # harness's own, which only a host with `/proc` gives.
    ADOPTION_READS_ROWS = Path("/proc/self/cwd").exists()

    def plant_rows(self, hand, session_id, prompted):
        """The rows the writer keeps for HAND's tmux pane, under their
        documented name: the start, and the first prompt's stated mode."""
        # The pane execs the native launcher. The fixture log's PID is its Python child.
        pane = self.tmux_read(hand.server, "display-message", "-p", "-t", hand.terminal, "#{pid} #{pane_pid}")
        pane.check_returncode()
        server, pid = map(int, pane.stdout.split())
        rows = [{"at": 1, "event": "SessionStart", "harness": "claude", "session_id": session_id,
                 "cwd": str(self.home), "source": "startup"}]
        if prompted:
            rows.append({"at": 2, "event": "UserPromptSubmit", "harness": "claude", "session_id": session_id,
                         "permission_mode": "default"})
        runtime = session_test.SKILLS / "agent-runtime/scripts/agent-runtime"
        identity = json.loads(subprocess.check_output(
            [str(runtime), "process", "identity", str(pid)], env=self.env, text=True))["result"]
        for row in rows:
            row.update(harness_pid=pid, harness_start=identity["start"])
        file = self.home / "tmp/lane-mail/overseer" / f"session-{server}-{hand.terminal.lstrip('%')}.jsonl"
        file.write_text("".join(json.dumps(row, separators=(",", ":")) + "\n" for row in rows))

    def refusal_candidate(self, case):
        return self.hand_started_harness("owner-" + case, "adopted-" + case)

    def test_an_adoption_refuses_before_it_changes_either_session(self):
        # The failure it stops: an adoption that binds, stops or replaces a
        # session the person did not name. Each refusal leaves the home's
        # records and both sessions as they stood.
        held = subprocess.Popen(["sleep", "600"])
        self.addCleanup(held.wait)
        self.addCleanup(held.kill)
        for case in ("occupied", "finished", "not-pid"):
            with self.subTest(case=case):
                if case == "occupied":
                    self.running()
                hand, adopted = self.refusal_candidate(case)
                if case == "finished":
                    self.finish(hand, adopted["pid"])
                records = [path.read_text() if path.exists() else None for path in (self.fleet, self.record)]
                answer, code = self.adopt(hand, held.pid if case == "not-pid" else adopted["pid"],
                                          withhold_cwd=case == "not-pid")
                self.assertEqual((answer["state"], answer["reason"], code),
                                 ("blocked", "name-conflict" if case == "occupied" else "selection-conflict", 1),
                                 self.stderr)
                if case != "occupied":
                    cause = {"finished": "terminal-finished", "not-pid": "pid-not-harness"}[case]
                    self.assertIn("jarvis-session: start=refused reason=selection-conflict cause=adopt cause=" + cause
                                  + " ", self.stderr)
                self.assertEqual([path.read_text() if path.exists() else None for path in (self.fleet, self.record)],
                                 records)
                if case != "finished":
                    os.kill(adopted["pid"], 0)
                self.assertTrue(hand.unrelated())
                self.call("stop")
                self.settled()

@herdr_row_class
class HerdrSuccessionContract(HerdrWorld, SuccessionContract):
    STAND_IN_WRITES_ROWS = True
    # Herdr's core reports the terminal's directory.
    ADOPTION_READS_ROWS = True

    @contextmanager
    def without_foreground_cwd(self, terminal):
        # Relay the real private core's JSON-RPC replies, omitting just the
        # cwd of the named terminal's foreground (Herdr 0.1.21 terminal.get).
        upstream = self.core.env["HC_SOCKET"]

        class Relay(socketserver.StreamRequestHandler):
            timeout = 10

            def handle(self):
                with socket.socket(socket.AF_UNIX) as core:
                    core.settimeout(self.timeout)
                    core.connect(upstream)
                    with core.makefile("rb") as replies:
                        for request in self.rfile:
                            core.sendall(request)
                            reply = replies.readline()
                            call = json.loads(request)
                            if call["method"] == "terminal.get" and call["params"]["terminal"] == terminal:
                                result = json.loads(reply)
                                if result.get("result", {}).get("address") == terminal:
                                    self.server.observed = True
                                    foreground = result["result"].get("foreground")
                                    if foreground is not None:
                                        foreground.pop("cwd", None)
                                        reply = json.dumps(result).encode() + b"\n"
                            self.wfile.write(reply)

        path = self.core.sockets / "no-cwd.sock"
        with socketserver.UnixStreamServer(str(path), Relay) as server:
            server.observed = False
            thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05})
            thread.start()
            try:
                yield str(path)
            finally:
                server.shutdown()
                thread.join()
                path.unlink()
        self.assertTrue(server.observed, "no matching terminal detail passed through the cwd fixture")

    def run_adoption(self, argv, hand, withhold_cwd):
        if not withhold_cwd:
            return super().run_adoption(argv, hand, withhold_cwd)
        # Run Jarvis's CLI in the usual child process. Only its selection
        # reads use the relay. Live adoption uses the original core socket.
        driver = """
import runpy, sys
from unittest.mock import patch

source, socket, *args = sys.argv[1:]
sys.argv = [source, *args]
session = runpy.run_path(source)
run = session['Session'].run

def without_cwd(self, argv, **kwargs):
    if argv[1:3] == ['controller', 'adopt'] and '--check' in argv:
        kwargs['env'] = dict(kwargs['env'], HC_SOCKET=socket)
    return run(self, argv, **kwargs)

with patch.object(session['Session'], 'run', without_cwd):
    sys.exit(session['main']())
"""
        with self.without_foreground_cwd(hand.terminal) as relay:
            source = session_test.SKILLS / "jarvis/scripts/lib/session.py"
            return subprocess.run([sys.executable, "-c", driver, str(source), relay, *argv[1:]],
                                  env=dict(hand.env, JARVIS_BASH=hand.env["JARVIS_TEST_BASH"]),
                                  capture_output=True, text=True, timeout=300)

    def hand_started_without_cwd(self, name, session_id):
        # A removed cwd also makes the Linux /proc lookup unusable. The
        # native fixture keeps running with that cwd after writing its row.
        cwd = self.root / "unlinked-cwd"
        cwd.mkdir()
        for fixture_name in (".fixture.json", ".fixture-harness.py"):
            (cwd / fixture_name).symlink_to(self.home / fixture_name)
        hand, adopted = self.hand_started_harness(name, session_id, cwd=cwd)
        for path in cwd.iterdir():
            path.unlink()
        cwd.rmdir()
        return hand, adopted

    def refusal_candidate(self, case):
        if case == "not-pid":
            return self.hand_started_without_cwd("owner-not-pid", "adopted-not-pid")
        return super().refusal_candidate(case)

    def test_live_adoption_refuses_when_the_foreground_cwd_is_unreadable(self):
        hand, _ = self.hand_started_without_cwd("missing-cwd", "missing-cwd")
        self.fleet.parent.mkdir(parents=True, exist_ok=True)
        empty = b'{"intents":[]}'
        self.fleet.write_bytes(empty)
        with self.without_foreground_cwd(hand.terminal) as relay:
            argv = [str(session_test.SKILLS / "agent-runtime/scripts/agent-runtime"), "controller", "adopt",
                    "--record", str(self.fleet), "--terminal", hand.terminal, "--harness", "claude"]
            result = subprocess.run(argv, cwd=self.home, env=dict(self.env, HC_SOCKET=relay),
                                    capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(json.loads(result.stdout)["refusal"]["key"], "hc-cwd-unreadable")
        self.assertEqual(self.fleet.read_bytes(), empty)
        self.assertIsNone(self.core.detail(hand.terminal).get("labels", {}).get("kendex.launch"))

    def on_host(self, settings):
        self.HOST_SETTINGS = settings
        self.write_settings()

    def test_succeed_moves_the_seat_from_tmux_to_herdr_and_back(self):
        # The failure it stops: a hand-over that cannot leave the host its
        # predecessor runs on, names a Herdr predecessor by a tmux pane it
        # does not have, or retires the predecessor before the successor
        # runs. AGENT_RUNTIME_HOST picks where each successor opens.
        self.on_host({})
        before = self.running()
        self.assertIsNone(before.get("herdr"))
        for settings, host in (({"AGENT_RUNTIME_HOST": "hc"}, "herdr"), ({}, "tmux")):
            with self.subTest(host=host):
                predecessor = self.started()[-1]
                self.on_host(settings)
                answer, code = self.succeed()
                self.assertEqual((answer["state"], code), ("running", 0), self.stderr + json.dumps(answer) + self.diagnostics())
                after = self.handed_over(before)
                successor = self.started()[-1]
                self.assertNotEqual(successor["pid"], predecessor["pid"])
                if host == "herdr":
                    self.assertEqual(after["herdr"]["terminal"]["core"]["id"], self.core.id)
                    self.assertEqual(self.call("status")[0]["terminal"]["server"], self.core.id)
                else:
                    self.assertIsNone(after.get("herdr"))
                    self.assertEqual(self.call("status")[0]["terminal"]["server"],
                                     SessionContract.home_terminal(self)[0])
                with self.assertRaises(ProcessLookupError):
                    os.kill(predecessor["pid"], 0)
                before = after


# Rows whose surface is tmux's alone: their tmux run is the proof.
HERDR_SUCCESSION_SKIPS = {
    "test_usage_wall_with_no_alternative_resumes_the_same_session_after_reset":
        "tmux-only: Herdr's usage-wall resume is the watch's, outside this suite",
    "test_a_provider_stop_resumes_the_same_session_and_keeps_its_episode":
        "tmux-only: Herdr's provider-stop resume is the watch's, outside this suite",
    "test_live_window_stays_in_front_through_handover": "tmux-only: a session's front window",
}
for _name, _reason in HERDR_SUCCESSION_SKIPS.items():
    setattr(HerdrSuccessionContract, _name, unittest.skip(_reason)(getattr(SuccessionContract, _name)))


class HandOverBound(unittest.TestCase):
    """The hand-over loop over agent-runtime's replies stood in for: the
    walk offers one account on every call and each failed attempt on it
    stamps a fresh mark, as when a mark the walk let expire during a long
    round of attempts sends the walk back to an account already tried.
    A transfer can report the failure itself or leave it for Jarvis to read."""

    FINISHED_FAILURE = ({"settled": {"outcome": "failed", "observation": {"note": "successor-not-ready"}}}, 3, None, "")

    def test_an_account_already_tried_in_the_call_ends_it(self):
        self.assert_failed_hand_over(self.FINISHED_FAILURE, pin_unfinished=False)

    def test_an_unfinished_transfer_that_fails_does_not_count_as_a_hand_over(self):
        self.assert_failed_hand_over(self.FINISHED_FAILURE, pin_unfinished=True)

    def test_an_unconfirmed_transfer_is_settled_by_the_reconcile(self):
        # The failure it stops: a transfer that answers its outcome
        # unconfirmed, as one that reads a Herdr predecessor's kept terminal
        # while its guard recovers it does, or that ends past the call's
        # deadline, answered as handing-over, read with no reconcile, or
        # ended by one unread status read after the transfer or after the
        # settle: the intent stays open, or a published hand-over answers
        # blocked.
        module = self.session_module()
        test, seen = self, {"transferred": False, "settled": False, "unreconciled": 0, "unread": 0, "answered": False}

        class World(module.Session):
            def __init__(self, home):
                self.home, self.path = str(home), home / "jarvis-session.json"
                self.deadline = time.monotonic() + 60

            def fleet(self):
                return self.path.with_name("fleet.json")

            def reach(self, socket):
                return []

            def ready_successor(self, *args, recorded=None):
                return {"successor": {"harness": "claude", "account": "/accounts/.bclaude"}, "expected": {}}, 0, None, ""

            def status(self, reconcile=True):
                # A read past the call's deadline is unread, as Session.status answers one.
                if time.monotonic() >= self.deadline:
                    raise module.Refusal("record-unreadable", "agent-runtime controller status: past the call's deadline")
                # The first read after the transfer is unread, as a refused
                # agent-runtime status read is.
                if seen["transferred"] and not seen["unread"]:
                    seen["unread"] += 1
                    raise module.Refusal("record-unreadable", "agent-runtime controller status: unread")
                # Any read after the one that showed the settled transfer is unread.
                if seen["answered"]:
                    raise module.Refusal("record-unreadable", "agent-runtime controller status: unread after the settle")
                # agent-runtime leaves the unconfirmed intent open until a reconcile settles it.
                if seen["transferred"] and reconcile:
                    seen["settled"] = True
                    seen["answered"] = True
                if seen["transferred"] and not seen["settled"]:
                    seen["unreconciled"] += 1
                    if seen["unreconciled"] > 3:
                        test.fail("the open transfer was read again with no reconcile")
                    return {"recorded": {"pane": "%1", "account": "/accounts/.aclaude", "generation": 1},
                            "open_intents": [{"op": "request-transfer"}], "live": True}
                return {"recorded": {"pane": "%1", "account": "/accounts/.bclaude",
                                     "generation": 2 if seen["settled"] else 1}, "open_intents": [], "live": True}

            def terminal(self, status):
                return {"server": "/server", "session": "jarvis", "window": "@1", "pane": "%1"}

            def runtime(self, *args, timeout=None):
                if args[:2] == ("controller", "transfer"):
                    seen["transferred"] = True
                    # The transfer ran past the call's deadline and left its
                    # outcome unconfirmed, the intent's reconcile its owner.
                    self.deadline = time.monotonic()
                    return {"settled": {"outcome": "unconfirmed"}}, 75, None, ""
                return None, 0, None, ""

        with tempfile.TemporaryDirectory() as home:
            home = Path(home)
            (home / "state").mkdir()
            (home / "state/handoff.md").write_text("handoff\n")
            try:
                answer, code = World(home)._hand_over({}, "context", "socket")
            except module.Refusal as refused:
                self.fail("the hand-over refused " + refused.reason)
        self.assertEqual((answer["state"], code, seen["settled"]), ("running", 0, True))

    def test_a_failed_transfer_answers_from_its_settled_read(self):
        # The failure it stops: a failed attempt that marks no account, read
        # again after its settle, so one unread read replaces handover-failed
        # and its note with record-unreadable.
        module = self.session_module()
        seen = {"transferred": False, "settled": False}

        class World(module.Session):
            def __init__(self, home):
                self.home, self.path = str(home), home / "jarvis-session.json"
                self.deadline = time.monotonic() + 60

            def fleet(self):
                return self.path.with_name("fleet.json")

            def reach(self, socket):
                return []

            def ready_successor(self, *args, recorded=None):
                return {"successor": {"harness": "claude", "account": "/accounts/.bclaude"}, "expected": {}}, 0, None, ""

            def status(self, reconcile=True):
                # Any read after the one that showed the settled transfer is unread.
                if seen["settled"]:
                    raise module.Refusal("record-unreadable", "agent-runtime controller status: unread after the settle")
                seen["settled"] = seen["transferred"]
                return {"recorded": {"pane": "%1", "account": "/accounts/.aclaude", "generation": 1, "unproved": []},
                        "open_intents": [], "live": True}

            def runtime(self, *args, timeout=None):
                if args[:2] == ("controller", "transfer"):
                    seen["transferred"] = True
                    # The attempt failed and stamped no unproved mark.
                    return {"settled": {"outcome": "failed", "observation": {"note": "successor-asking"}}}, 3, None, ""
                return None, 0, None, ""

        with tempfile.TemporaryDirectory() as home:
            home = Path(home)
            (home / "state").mkdir()
            (home / "state/handoff.md").write_text("handoff\n")
            with self.assertRaises(module.Refusal) as refused:
                World(home)._hand_over({}, "context", "socket")
        self.assertEqual((refused.exception.reason, seen["settled"]), ("handover-failed", True))
        self.assertIn("successor-asking", refused.exception.detail)

    @staticmethod
    def session_module():
        path = session_test.SKILLS / "jarvis/scripts/lib/session.py"
        spec = importlib.util.spec_from_file_location("jarvis_session_bound", path)
        module = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, {"JARVIS_BASH": os.environ.get("JARVIS_TEST_BASH", "bash")}):
            spec.loader.exec_module(module)
        return module

    def assert_failed_hand_over(self, transfer_reply, *, pin_unfinished):
        module = self.session_module()
        test, account = self, "/accounts/.bclaude"

        class World(module.Session):
            def __init__(self, home):
                self.home, self.path, self.transfers = str(home), home / "jarvis-session.json", 0
                self.unproved, self.deadline = [], time.monotonic() + 60

            def fleet(self):
                return self.path.with_name("fleet.json")

            def reach(self, socket):
                return []

            def status(self, reconcile=True):
                return {"recorded": {"pane": "%1", "account": "/accounts/.aclaude", "generation": 1,
                                     "unproved": self.unproved}}

            def ready_successor(self, *args, recorded=None):
                return {"successor": {"harness": "claude", "account": account}, "expected": {}}, 0, None, ""

            def runtime(self, *args, timeout=None):
                if args[:2] != ("controller", "transfer"):
                    return None, 0, None, ""
                self.transfers += 1
                if self.transfers > 2:
                    test.fail("the walk's offer of an account already tried relaunched onto it")
                result, code, refusal, errors = transfer_reply
                note = result["settled"]["observation"]["note"]
                self.unproved = [{"account": account, "note": note, "at": str(self.transfers)}]
                if pin_unfinished and self.transfers == 1 and code == 3:
                    # agent-runtime's Settled::status can report the failed job
                    # in this reply. Expose it as unfinished first so Jarvis
                    # must read the settled failure from the controller status.
                    return {"settled": {"outcome": "unconfirmed"}}, 0, refusal, errors
                return transfer_reply

        with tempfile.TemporaryDirectory() as home:
            home = Path(home)
            (home / "state").mkdir()
            (home / "state/handoff.md").write_text("handoff\n")
            world = World(home)
            with self.assertRaises(module.Refusal) as refused:
                world._hand_over({}, "context", "socket")
        self.assertEqual((refused.exception.reason, world.transfers), ("handover-failed", 1))


class ProviderStopDecision(unittest.TestCase):
    """The provider stop over agent-runtime's replies stood in for: the
    pane's read, `controller successor --stop provider`'s decision, and the
    deliver or transfer the decision names."""

    def test_a_busy_pane_decides_nothing_and_each_action_is_taken_as_decided(self):
        # The failure it stops: a decision asked while the resumed turn still
        # runs, which ages the episode past its patience and moves a session
        # that works; a pane at a dialog or unjudged read as busy on every
        # check, so the session never resumes and nobody is told; a move the
        # decision did not name, a resume never typed, a transfer that keeps
        # the stopped account, or a walk that cannot judge another provider
        # dropped, so a session that never moves says nothing of why.
        path = session_test.SKILLS / "jarvis/scripts/lib/session.py"
        spec = importlib.util.spec_from_file_location("jarvis_session_provider", path)
        module = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, {"JARVIS_BASH": os.environ.get("JARVIS_TEST_BASH", "bash")}):
            spec.loader.exec_module(module)
        recorded = {"pane": "%1", "server": "4242", "server_socket": "/sock", "server_start": 1, "cwd": "/home",
                    "harness": "claude", "harness_pid": 7, "harness_start": "lstart:1", "session_id": "s1",
                    "account": "/accounts/.aclaude", "generation": 1}
        codex, copilot = {"harness": "codex", "account": "/accounts/.ccodex"}, {
            "harness": "copilot", "account": "/accounts/.dcopilot"}
        decided = {"since": 100, "last": 160}
        # agent-runtime `deliver --no-paste`'s refusal of a pane that is not
        # idle names its state, and nothing else of an unjudged one.
        refused = lambda state: (None, 1, {"key": "deliver-refused", "fields": [["pane", "%1"], ["state", state]],
                                          "text": "refused"}, "")
        idle = ({}, 0, {}, "")
        walk_refused = {"walk_refused": {"key": "account-unjudged", "fields": [["account", "/accounts/.ccodex"]],
                                         "text": "unjudged"}}
        policy = "/config/kendex/account-policy.env"
        policy_refusal = {"action": {"action": "resume"}, "walk_refused": {
            "key": "settings-invalid", "fields": [["path", policy], ["line", "2"],
                                                  ["reason", "account-policy-assignment"]]}}
        unread = {"walk": {"unread": ["codex-b", "copilot-a"]}}
        # A successor whose account path fills the detail's bound once named.
        long = {"harness": "codex", "account": "/accounts/" + "c" * 200}
        # Each row: the pane's read, the decision's action, what each
        # decision adds to its answer, the successor each one chooses, whose
        # first transfer fails where there are two, the outcome (the recovery
        # answered with its walk key, or the refusal's state and reason, and
        # a key its detail names), and whether a line is typed.
        for name, pane, action, adds, successors, outcome, typed in (
                ("working", refused("working"), None, [], [], ("busy", None), False),
                ("unjudged", refused("unjudged"), None, [], [], ("failed", "handover-failed", "unjudged"), False),
                ("asking", refused("asking"), None, [], [], ("failed", "handover-failed", "asking"), False),
                ("resume", idle, "resume", [{}], [None], ("resumed", None), True),
                ("resume, walk refused", idle, "resume", [walk_refused], [None], ("resumed", "account-unjudged"), True),
                ("resume, walk unread", idle, "resume", [unread], [None], ("resumed", "walk-unread"), True),
                ("move", idle, "move-provider", [{}], [codex], ("moved", None), False),
                # A successor that fails is passed for the next the decision chooses.
                ("move again", idle, "move-provider", [{}, {}], [codex, copilot], ("moved", None), False),
                # The next decision's walk refused: the refusal names its key.
                ("move, then walk refused", idle, "move-provider", [{}, walk_refused], [codex, None],
                 ("failed", "handover-failed", "account-unjudged"), False),
                ("move, then policy refused", idle, "move-provider", [{}, policy_refusal], [codex, None],
                 ("failed", "handover-failed", (policy, "line=2", "cause=account-policy-assignment")), False),
                # A walk that chose none past entries it read unread is named
                # as the resume names it, ahead of the accounts tried.
                ("move, then walk unread", idle, "move-provider", [{}, unread], [long, None],
                 ("failed", "handover-failed", "walk-unread"), False)):
            with self.subTest(row=name):
                calls = {"decisions": [], "lines": 0, "transfers": [], "settled": None}
                unproved = []

                class World(module.Session):
                    def __init__(self, home):
                        self.home, self.path = str(home), home / "jarvis-session.json"
                        # The home's successors open on tmux.
                        self.host, self.deadline = "", time.monotonic() + 60

                    def fleet(self):
                        return self.path.with_name("fleet.json")

                    def reach(self, socket):
                        return []

                    def status(self, reconcile=True):
                        return {"recorded": dict(recorded, unproved=list(unproved)), "open_intents": []}

                    def settled_transfer(self, generation):
                        # The transfer's job settled as its reply said.
                        return calls["settled"], self.status()

                    def ready_successor(self, *args, recorded=None):
                        calls["decisions"].append([str(arg) for arg in args])
                        asked = len(calls["decisions"]) - 1
                        return {"action": {"action": action}, "episode": decided, "successor": successors[asked],
                                "expected": {"generation": 1}, **adds[asked]}, 0, None, ""

                    def reply(self, *args, timeout=None, track_launch=False, host=None):
                        if args[:2] == ("deliver", "--no-paste"):
                            return pane
                        if args[:2] == ("deliver", "--line"):
                            calls["lines"] += 1
                            return {"delivery": "confirmed"}, 0, {}, ""
                        if args[:2] == ("controller", "handoff"):
                            body = Path(args[args.index("--body") + 1]).read_bytes()
                            handoff = Path(args[args.index("--handoff") + 1])
                            handoff.parent.mkdir(exist_ok=True)
                            handoff.write_bytes(b"Start here: fixture generation=1\n\n" + body)
                        if args[:2] == ("controller", "transfer"):
                            calls["transfers"].append(json.loads(Path(args[args.index("--request") + 1]).read_text()))
                            if len(calls["transfers"]) < len(successors):
                                unproved.append({"account": successors[0]["account"], "at": "1",
                                                 "note": "successor-not-signed-in"})
                                calls["settled"] = 3
                                return {}, 3, {}, ""
                            calls["settled"] = 0
                        return {}, 0, {}, ""

                with tempfile.TemporaryDirectory() as home:
                    home = Path(home)
                    try:
                        answer, code = World(home).provider_stop({}, {"recorded": recorded}, (100, 130))
                        got = (answer["provider_recovery"], answer.get("provider_walk"))
                        self.assertEqual(code, 0)
                        self.assertEqual(answer.get("episode"), decided if action else None)
                    except module.Refusal as refusal:
                        fields = (outcome[2],) if isinstance(outcome[2], str) else outcome[2]
                        got = (refusal.state, refusal.reason,
                               outcome[2] if all(field in refusal.detail for field in fields) else refusal.detail)
                self.assertEqual(got, outcome)
                self.assertEqual(len(calls["decisions"]), len(adds))
                for words in calls["decisions"]:
                    self.assertEqual(words[words.index("--stop"):words.index("--stop") + 6],
                                     ["--stop", "provider", "--since", "100", "--last", "130"])
                self.assertEqual(calls["lines"], 1 if typed else 0)
                self.assertEqual([(request["successor"]["harness"], request["successor"]["account"], request["cause"],
                                   request.get("exclude_account"), request["expected"])
                                  for request in calls["transfers"]],
                                 [(successor["harness"], successor["account"], "walled", recorded["account"],
                                   {"generation": 1}) for successor in successors if successor])


class SuiteStop(unittest.TestCase):
    """A succession suite stopped mid-run, as the battery runner stops an
    overdue suite: its tmux server and fake harness must not outlive it,
    since a lane's park reads a live fake harness as a live session."""

    ROW = "test_a_context_succession_keeps_the_account_and_retires_the_predecessor_after_its_proof"

    @staticmethod
    def launches(run):
        rows = [json.loads(line) for path in run.glob("*/rows.jsonl")
                for line in path.read_text().splitlines(keepends=True) if line.endswith("\n")]
        return [row for row in rows if "pid" in row]

    def test_a_suite_stopped_by_term_leaves_no_process_of_its_run(self):
        self.stop_suite("SuccessionContract." + self.ROW)

    @unittest.skipUnless(herdr_available() and Path("/proc/self/environ").is_file(),
                         "hc-missing: Herdr's hc is not installed here, or no /proc reads a process's environment")
    def test_a_herdr_suite_stopped_by_term_leaves_no_core_or_harness(self):
        # The private core's server names no folder of the run in its
        # command line; it, its holder and every program in its terminals
        # hold the run's folder in their environment.
        self.stop_suite("HerdrSuccessionContract." + self.ROW, environ=True)

    def stop_suite(self, row, *, environ=False):
        """ROW run as its own suite and stopped by TERM once its fake harness
        runs: no process of the run is left, by its command line, or with
        ENVIRON by its environment too."""
        scope = Path(os.environ[SCOPE])
        env = {key: value for key, value in os.environ.items() if key not in (SCOPE, "TMUX_TMPDIR", "TMUX", "TMUX_PANE")}
        env["PATH"] = os.pathsep.join(entry for entry in env["PATH"].split(os.pathsep) if Path(entry).parent != scope)
        tmux = shutil.which("tmux", path=env["PATH"])
        with tempfile.TemporaryDirectory() as scratch:
            run = Path(scratch).resolve()
            env |= {"TMPDIR": str(run), "JARVIS_TEST_NATIVE": str(session_test.HARNESS)}
            suite = subprocess.Popen([sys.executable, str(Path(__file__).resolve()), row], env=env,
                                     start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            # The child's session is outside this suite's group: a TERM that
            # ends this suite stops the child first, then takes its own route.
            previous = signal.getsignal(signal.SIGTERM)

            def stopped(signum, frame):
                if suite.poll() is None:
                    os.killpg(suite.pid, signal.SIGTERM)
                    suite.wait(timeout=60)
                signal.signal(signum, previous)
                os.kill(os.getpid(), signum)
            signal.signal(signal.SIGTERM, stopped)
            try:
                deadline = time.monotonic() + 120
                while not self.launches(run):
                    self.assertIsNone(suite.poll(), "the suite ended before its fake harness started")
                    self.assertLess(time.monotonic(), deadline, "the fake harness never started")
                    time.sleep(0.1)
                os.killpg(suite.pid, signal.SIGTERM)
                self.assertEqual(suite.wait(timeout=60), -signal.SIGTERM)
                # A process of the run names its folder, a harness session id or
                # its home's tmux server label. The runtime's own controller job
                # ends by itself once its server is gone, hence the wait.
                marks = [str(run)] + [mark for row in self.launches(run) for mark in (row["id"], self.label(row))]
                deadline = time.monotonic() + 30
                while True:
                    table = subprocess.run(["ps", "-A", "-ww", "-o", "pid=,args="], capture_output=True, text=True,
                                           check=True).stdout
                    left = [line for line in table.splitlines() if any(mark in line for mark in marks)]
                    if environ:
                        left += ["%d (environment) %s" % (pid, args) for pid, args in self.holding(run)]
                    if not left:
                        break
                    self.assertLess(time.monotonic(), deadline, "left running:\n" + "\n".join(left))
                    time.sleep(0.2)
            finally:
                signal.signal(signal.SIGTERM, previous)
                if suite.poll() is None:
                    os.killpg(suite.pid, signal.SIGKILL)
                    suite.wait()
                # A failed row stops a server the child left outside any scope
                # before its scratch goes; the child's own shutdown owns the
                # servers in its scope folder.
                for row in self.launches(run):
                    subprocess.run([tmux, "-L", self.label(row), "kill-server"], env=env, capture_output=True, timeout=10)

    @staticmethod
    def label(row):
        return "jarvis-" + hashlib.sha256(os.fsencode(row["cwd"])).hexdigest()[:32]

    @staticmethod
    def holding(run):
        """This user's processes whose environment names RUN, with their command lines."""
        mark, found = os.fsencode(str(run)), []
        for entry in Path("/proc").iterdir():
            if not entry.name.isdecimal() or int(entry.name) == os.getpid():
                continue
            try:
                if mark in (entry / "environ").read_bytes():
                    found.append((int(entry.name), (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(
                        errors="replace")))
            except OSError:
                # Another user's process, or one that ended during the walk.
                continue
        return found

if __name__ == "__main__":
    with native_launcher() as native:
        session_test.HARNESS = native
        # The session rows SuccessionContract inherits run in their own suite.
        unittest.main(defaultTest=[cls.__name__ + "." + name for cls in (SuccessionContract, HerdrSuccessionContract)
                                   for name in {**vars(SuccessionContract), **vars(cls)} if name.startswith("test_")]
                      + ["ProviderStopDecision." + name for name in vars(ProviderStopDecision) if name.startswith("test_")]
                      + ["HandOverBound.test_an_account_already_tried_in_the_call_ends_it",
                         "HandOverBound.test_an_unfinished_transfer_that_fails_does_not_count_as_a_hand_over",
                         "HandOverBound.test_an_unconfirmed_transfer_is_settled_by_the_reconcile",
                         "HandOverBound.test_a_failed_transfer_answers_from_its_settled_read",
                         "SuiteStop.test_a_suite_stopped_by_term_leaves_no_process_of_its_run",
                         "SuiteStop.test_a_herdr_suite_stopped_by_term_leaves_no_core_or_harness"])
