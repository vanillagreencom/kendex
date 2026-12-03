import assert from "node:assert/strict";
import test, { after } from "node:test";
import { inspect } from "node:util";
import { execCapture } from "../extensions/subagent/pane.js";
import { cleanupTempRuntimes, importRuntimeCopy, tempRuntime, writeRuntimeCopy } from "./browser-fixture.js";

after(cleanupTempRuntimes);

test("command capture requires a fixed probe or a resolver-approved bridge", async () => {
   const { symlinkSync } = await import("node:fs");
   const { join } = await import("node:path");
   const runtime = await import("../extensions/subagent/pane.js");
   const root = tempRuntime();
   const bridge = join(root, "bridge path ' with spaces");
   symlinkSync(process.execPath, bridge);
   const options = { env: { PATH: "/usr/bin:/bin", HOME: root, TMPDIR: root } };
   const refused = async (capture: typeof execCapture) => {
      for (const [command, args] of [
         [bridge, ["-e", 'console.log("unexpected execution")']],
         ["bash", ["-c", "printf unexpected"]],
         ["bash", ["-lc", "command -v pi-bridge || true", "extra"]],
      ] as const) {
         const result = await capture(command, [...args], options);
         assert.equal(result.code, 1, "an unapproved command must not start");
         assert.equal(result.stdout, "");
         assert.ok(result.error instanceof Error);
      }
   };
   await refused(execCapture);
   const mutant = await importRuntimeCopy("pane.ts", ': undefined;\n\t\tif (proc === undefined)', ': spawner(command, args, spawnOptions);\n\t\tif (proc === undefined)') as typeof runtime;
   await assert.rejects(refused(mutant.execCapture), /an unapproved command must not start/);
   const arbitraryShell = await importRuntimeCopy("pane.ts", 'command === "bash" && args.length === 2 && args[0] === "-lc" && args[1] === "command -v pi-bridge || true"', 'command === "bash"') as typeof runtime;
   await assert.rejects(refused(arbitraryShell.execCapture), /an unapproved command must not start/);
   for (const [command, args] of [
      ["tmux", ["-V"]], ["ps", ["-p", String(process.pid)]], ["bash", ["-lc", "command -v pi-bridge || true"]],
      [process.execPath, ["-e", 'console.log("fixture")']],
   ] as const) {
      const result = await execCapture(command, [...args], options);
      assert.equal(result.code, 0);
      assert.equal(result.error, undefined);
   }
   const previous = process.env.PI_BRIDGE_BIN;
   process.env.PI_BRIDGE_BIN = bridge;
   try {
      assert.equal(await runtime.resolvePiBridgeBin(), bridge);
      const result = await execCapture(bridge, ["-e", 'console.log("resolved bridge")'], options);
      assert.equal(result.code, 0);
      assert.equal(result.stdout.trim(), "resolved bridge");
      const bridgeArgs = await execCapture(bridge, ["-e", 'console.log(process.argv[1])', "--", "-c"], options);
      assert.equal(bridgeArgs.code, 0, inspect(bridgeArgs, { depth: null, maxStringLength: null }));
      assert.equal(bridgeArgs.stdout.trim(), "-c", "bridge arguments must stay data even when they match a shell flag");
   } finally {
      if (previous === undefined) delete process.env.PI_BRIDGE_BIN;
      else process.env.PI_BRIDGE_BIN = previous;
   }
});

// The extension starts a bridge lookup when it loads, and parallel pane
// dispatch starts one per task. On a PATH-only install each lookup waits on
// the login-shell probe, so lookups settle in either order.
const BRIDGE_ADMISSION_GUARD = "if (lookup > latestSettledPiBridgeLookup) {";
const settleOrders = [
	{ name: "a stale older lookup that settles last keeps the newer bridge", settle: ["newer", "older"], run: "newer", control: "{" },
	{ name: "an older lookup that settles first runs the bridge it returned", settle: ["older"], run: "older", control: "if (lookup === latestPiBridgeLookup) {" },
] as const;

async function settledBridgeLookup(runtime: typeof import("../extensions/subagent/pane.js"), row: (typeof settleOrders)[number]): Promise<void> {
	const { symlinkSync } = await import("node:fs");
	const { join } = await import("node:path");
	const { clearPackageConfigCache } = await import("../extensions/subagent/package-config.js");
	const root = tempRuntime();
	const bridges = { older: join(root, "older-bridge"), newer: join(root, "newer-bridge") };
	for (const bridge of Object.values(bridges)) symlinkSync(process.execPath, bridge);
	const previous = { bin: process.env.PI_BRIDGE_BIN, dir: process.env.PI_CODING_AGENT_DIR };
	const probes: Array<() => void> = [];
	const found = [bridges.older, bridges.newer];
	let lookups: Record<"older" | "newer", Promise<string | undefined>> | undefined;
	delete process.env.PI_BRIDGE_BIN;
	process.env.PI_CODING_AGENT_DIR = root;
	clearPackageConfigCache();
	runtime.setPaneExecCaptureForTests(async () => {
		const stdout = found[probes.length];
		await new Promise<void>((resolve) => probes.push(resolve));
		return { code: 0, stdout, stderr: "" };
	});
	try {
		lookups = { older: runtime.resolvePiBridgeBin(), newer: runtime.resolvePiBridgeBin() };
		assert.equal(probes.length, 2, "both lookups must reach the login-shell probe");
		runtime.setPaneExecCaptureForTests();
		for (const which of row.settle) {
			probes[which === "older" ? 0 : 1]!();
			assert.equal(await lookups[which], bridges[which]);
		}
		const result = await runtime.execCapture(bridges[row.run], ["-e", 'console.log("admitted")'], { env: { PATH: "/usr/bin:/bin", HOME: root, TMPDIR: root } });
		assert.equal(result.code, 0, "a settled lookup's bridge must stay approved until a later-started lookup settles");
		assert.equal(result.stdout.trim(), "admitted");
	} finally {
		for (const release of probes) release();
		runtime.setPaneExecCaptureForTests();
		if (lookups) await Promise.allSettled(Object.values(lookups));
		if (previous.bin === undefined) delete process.env.PI_BRIDGE_BIN;
		else process.env.PI_BRIDGE_BIN = previous.bin;
		if (previous.dir === undefined) delete process.env.PI_CODING_AGENT_DIR;
		else process.env.PI_CODING_AGENT_DIR = previous.dir;
		clearPackageConfigCache();
	}
}

for (const row of settleOrders) {
	test(`bridge lookups settling out of order: ${row.name}`, async () => {
		const runtime = await import("../extensions/subagent/pane.js");
		await settledBridgeLookup(runtime, row);
		const mutant = await importRuntimeCopy("pane.ts", BRIDGE_ADMISSION_GUARD, row.control) as typeof runtime;
		await assert.rejects(settledBridgeLookup(mutant, row), /must stay approved/);
	});
}

async function stalled(capture: typeof execCapture): Promise<void> {
	const root = tempRuntime();
	// Real time here lets the OS start and reap a SIGTERM-resistant faux bridge.
	const result = await capture(process.execPath, ["-e", 'process.on("SIGTERM", () => {}); console.log(process.pid); setTimeout(() => console.log("natural-exit"), 2000)'], {
		cwd: root, timeoutMs: 200, signal: AbortSignal.timeout(1600), env: { PATH: "/usr/bin:/bin", HOME: root, TMPDIR: root },
	});
	assert.match(String(result.error), /timed out/);
	assert.equal(result.code, 1);
	assert.ok(!result.stdout.includes("natural-exit"), "kill escalation must end the stalled bridge");
	const pid = Number(result.stdout.trim());
	assert.ok(pid > 0, "faux bridge must have started");
	assert.throws(() => process.kill(pid, 0), { code: "ESRCH" }, "no bridge child may survive the timeout");
}

test("execCapture deadlines reap a stalled bridge, including kill escalation", { timeout: 10_000 }, async () => {
	await stalled(execCapture);
	const mutant = await importRuntimeCopy("pane.ts", 'setTimeout(() => stop(new Error(`${command} timed out after ${timeoutMs}ms`)), timeoutMs)', 'setTimeout(() => {}, timeoutMs)') as typeof import("../extensions/subagent/pane.js");
	await assert.rejects(stalled(mutant.execCapture), /timed out/);
	const noEscalation = await importRuntimeCopy("pane.ts", 'if (failure) kill("SIGKILL");', 'if (failure) void failure;', [
		{ before: 'kill("SIGKILL");\n\t\t\t\tcloseBound', after: 'void failure;\n\t\t\t\tcloseBound' },
	]) as typeof import("../extensions/subagent/pane.js");
	await assert.rejects(stalled(noEscalation.execCapture), /kill escalation must end/);
});

async function cancelledCapture(capture: typeof execCapture): Promise<void> {
	const controller = new AbortController();
	controller.abort(new Error("cancelled-before-spawn"));
	const result = await capture("missing-command-must-not-spawn", [], { signal: controller.signal, env: {} });
	assert.equal(result.error, controller.signal.reason, "pre-spawn cancellation must retain the abort reason");
}

test("an already cancelled capture starts nothing", async () => {
	await cancelledCapture(execCapture);
	const mutant = await importRuntimeCopy("pane.ts", 'if (signal?.aborted) return { code: 1, stdout: "", stderr: "Command aborted", error: signal.reason };', 'if (signal?.aborted) void signal.reason;') as typeof import("../extensions/subagent/pane.js");
	await assert.rejects(cancelledCapture(mutant.execCapture), /pre-spawn cancellation/);
});

test("in-flight capture cancellation terminates the child", async () => {
	const cancelled = async (capture: typeof execCapture) => {
		const root = tempRuntime();
		// The OS must launch the faux bridge before the caller cancels it.
		const result = await capture(process.execPath, ["-e", 'console.log(process.pid); setTimeout(() => {}, 2000)'], {
			timeoutMs: 10_000, signal: AbortSignal.timeout(200), env: { PATH: "/usr/bin:/bin", HOME: root, TMPDIR: root },
		});
		assert.match(String(result.error), /aborted/);
		const pid = Number(result.stdout.trim());
		assert.ok(pid > 0);
		assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
	};
	await cancelled(execCapture);
	const mutant = await importRuntimeCopy("pane.ts", 'signal?.addEventListener("abort", abort, { once: true });', 'void signal;') as typeof import("../extensions/subagent/pane.js");
	await assert.rejects(cancelled(mutant.execCapture), /aborted/);
});

test("command capture bounds each retained output stream", async () => {
	for (const stream of ["stdout", "stderr"] as const) {
		const bounded = async (capture: typeof execCapture) => {
			const root = tempRuntime();
			const result = await capture(process.execPath, ["-e", `process.${stream}.write("x".repeat(2 * 1024 * 1024))`], {
				env: { PATH: "/usr/bin:/bin", HOME: root, TMPDIR: root }, timeoutMs: 10_000,
			});
			assert.equal(result.code, 0);
			assert.equal(result[stream].length, 1024 * 1024, "retained command output must be bounded");
		};
		await bounded(execCapture);
		const mutant = await importRuntimeCopy("pane.ts", `${stream} = (${stream} + data.toString()).slice(-COMMAND_CAPTURE_LIMIT);`, `${stream} = (${stream} + data.toString());`) as typeof import("../extensions/subagent/pane.js");
		await assert.rejects(bounded(mutant.execCapture), /retained command output must be bounded/);
	}
});

async function interruptedLifecycle(runtime: typeof import("../extensions/subagent/pane.js")): Promise<void> {
	const { writePaneRegistry, readPaneRegistry } = await import("../extensions/subagent/tasks.js");
	const { paneSessionPath } = await import("../extensions/subagent/paths.js");
	const { mkdirSync, writeFileSync, readFileSync } = await import("node:fs");
	const { dirname } = await import("node:path");
	const { testAgent, mockPiEvents } = await import("./single-agent-fixture.js");
	const { withChildBudget } = await import("../extensions/subagent/child-budget.js");
	for (const [operation, interruption] of [
		["force", "timeout"], ["resume", "timeout"], ["stop", "timeout"], ["kill", "timeout"],
		["force", "cancel"], ["resume", "cancel"], ["stop", "cancel"],
	] as const) {
		const root = tempRuntime();
		const controller = new AbortController();
		const pi = mockPiEvents([]);
		const agent = { ...testAgent(), pane: true };
		const session = paneSessionPath(root, agent.name);
		mkdirSync(dirname(session), { recursive: true });
		writeFileSync(session, "live session");
		const entry = { agent: agent.name, paneId: "%42", windowName: "agent:test", cwd: root, sessionFile: session, promptFile: "prompt", launcherFile: "launcher", startedAt: "2026-10-01T00:00:00Z" };
		await writePaneRegistry(root, { [agent.name]: entry });
		runtime.setPaneExecCaptureForTests(async (_command, args) => {
			if (interruption === "cancel") controller.abort(new Error("cancel pane preparation"));
			if (operation === "kill" && args[0] === "display-message") return { code: 0, stdout: "%42", stderr: "" };
			return { code: 1, stdout: "", stderr: "tmux interrupted", ...(operation === "kill" ? {} : { error: new Error("tmux interrupted") }) };
		});
		try {
			const call = withChildBudget(pi, root, controller.signal, () => operation === "stop" || operation === "kill" ? runtime.stopPersistentPane(root, agent.name)
				: runtime.runPersistentPaneAgent(root, root, "parent", [agent], agent.name, "inspect", undefined, undefined, undefined, undefined, pi, operation === "force", operation === "resume" ? "latest" : undefined));
			await assert.rejects(call);
			assert.equal(readFileSync(session, "utf8"), "live session", "interrupted probe must preserve live session");
			assert.deepEqual(await readPaneRegistry(root), { [agent.name]: entry }, "failed stop must preserve pane ownership");
		} finally { runtime.setPaneExecCaptureForTests(); }
	}
}

test("interrupted pane probes and failed kill preserve session and ownership", async () => {
	const runtime = await import("../extensions/subagent/pane.js");
	await interruptedLifecycle(runtime);
	const absent = await importRuntimeCopy("pane.ts", 'const result = await execCapture("tmux", args);\n\tif (result.error) throw result.error;', 'const result = await execCapture("tmux", args);\n\tvoid result.error;') as typeof runtime;
	await assert.rejects(interruptedLifecycle(absent), /ENOENT|interrupted probe must preserve live session/);
	const falseStop = await importRuntimeCopy("pane.ts", "if (result.code !== 0) throw new Error(`Failed to kill tmux pane ${paneId}: ${result.stderr || result.stdout}`);", "void result.code;") as typeof runtime;
	await assert.rejects(interruptedLifecycle(falseStop), /Missing expected rejection/);
});

async function cancelledReset(runtime: typeof import("../extensions/subagent/pane.js")): Promise<void> {
	const { withChildBudget } = await import("../extensions/subagent/child-budget.js");
	const { paneSessionPath } = await import("../extensions/subagent/paths.js");
	const { mkdirSync, writeFileSync, readFileSync } = await import("node:fs");
	const { dirname } = await import("node:path");
	const { mockPiEvents } = await import("./single-agent-fixture.js");
	const root = tempRuntime();
	const session = paneSessionPath(root, "engineer");
	mkdirSync(dirname(session), { recursive: true });
	writeFileSync(session, "live session");
	const controller = new AbortController();
	await withChildBudget(mockPiEvents([]), root, controller.signal, async () => {
		controller.abort(new Error("cancel reset"));
		await runtime.resetPersistentPaneSession(root, "engineer").catch(() => {});
	});
	assert.equal(readFileSync(session, "utf8"), "live session", "cancelled session reset must preserve the session");
}

test("session file effects stop on cancellation", async () => {
	const runtime = await import("../extensions/subagent/pane.js");
	await cancelledReset(runtime);
	const mutant = await importRuntimeCopy("pane.ts", "export async function resetPersistentPaneSession(runtimeRoot: string, agentName: string): Promise<string | undefined> {\n\tchildSignal()?.throwIfAborted();", "export async function resetPersistentPaneSession(runtimeRoot: string, agentName: string): Promise<string | undefined> {", [{ before: "childSignal()?.throwIfAborted();\n\tawait fs.promises.rename(sessionFile, archived);", after: "await fs.promises.rename(sessionFile, archived);" }]) as typeof runtime;
	await assert.rejects(cancelledReset(mutant), /ENOENT/);
});

async function nestedShutdown(capture: typeof execCapture): Promise<void> {
	const { withChildBudget } = await import("../extensions/subagent/child-budget.js");
	const { mockPiEvents } = await import("./single-agent-fixture.js");
	const { existsSync, readFileSync } = await import("node:fs");
	const { join } = await import("node:path");
	const root = tempRuntime();
	const pidFile = join(root, "pid");
	const naturalFile = join(root, "natural");
	let shutdown!: () => Promise<void>;
	const pi = mockPiEvents([]);
	pi.on = (_event: string, handler: () => Promise<void>) => { shutdown = handler; return () => {}; };
	const call = withChildBudget(pi, root, undefined, () => capture(process.execPath, ["-e", 'process.on("SIGTERM", () => {}); require("node:fs").writeFileSync(process.argv[1], String(process.pid)); setTimeout(() => require("node:fs").writeFileSync(process.argv[2], "natural-exit"), 2000)', pidFile, naturalFile], { timeoutMs: 10_000, env: { PATH: "/usr/bin:/bin", HOME: root, TMPDIR: root } }));
	const settled = Promise.allSettled([call]);
	try {
		// Wait for the real child to install its signal handler before shutdown.
		for (let i = 0; i < 100 && !existsSync(pidFile); i++) await new Promise((resolve) => setTimeout(resolve, 10));
		assert.ok(existsSync(pidFile));
		await shutdown();
		await settled;
		assert.equal(existsSync(naturalFile), false, "shutdown must cancel nested capture without an explicit signal");
		assert.throws(() => process.kill(Number(readFileSync(pidFile, "utf8")), 0), { code: "ESRCH" });
	} finally { await Promise.allSettled([call]); }
}

test("shutdown drains nested capture and its escalation", async () => {
	await nestedShutdown(execCapture);
	const mutant = await importRuntimeCopy("pane.ts", "const signal = options.signal ?? childSignal();", "const signal = options.signal;") as typeof import("../extensions/subagent/pane.js");
	await assert.rejects(nestedShutdown(mutant.execCapture), /shutdown must cancel nested capture/);
});

// The new process does not inherit the suite's optional Pi peer mocks.
// Only those dependencies are neutral; budget and capture remain production.
// Every path arrives as argv: root, pid file, budget module, capture module.
// The faux bridge outlives the deadline, so only a kill can end it in time.
const PARENT_EXIT = `import { mock } from "bun:test";
import { existsSync } from "node:fs";
const [root, pidFile, budgetFile, paneFile] = process.argv.slice(1);
mock.module("@earendil-works/pi-coding-agent", () => ({
getAgentDir: () => root, parseFrontmatter: () => { throw new Error("unused discovery"); },
withFileMutationQueue: (_path, action) => action()
}));
mock.module("@earendil-works/pi-tui", () => ({
Container: class {}, Spacer: class {}, truncateToWidth: text => text,
visibleWidth: text => text.length, wrapTextWithAnsi: text => [text]
}));
const { withChildBudget } = await import(budgetFile);
const { execCapture } = await import(paneFile);
let shutdown;
const pi = { on(_event, handler) { shutdown = handler; return () => {}; } };
// Pi owns the tool call's outcome; this parent awaits only its shutdown handlers.
withChildBudget(pi, root, undefined, () => execCapture(process.execPath, ["-e", 'process.on("SIGTERM", () => {}); require("node:fs").writeFileSync(process.argv[1], String(process.pid)); setTimeout(() => {}, 10_000)', "--", pidFile], { env: { PATH: "/usr/bin:/bin", HOME: root, TMPDIR: root } })).catch(() => {});
try {
for (let i = 0; i < 100 && !existsSync(pidFile); i++) await new Promise(resolve => setTimeout(resolve, 10));
if (!existsSync(pidFile)) throw new Error("faux bridge did not start");
} finally { await shutdown(); }
process.exit(0);`;

async function parentExit(budgetFile: string, paneFile: string): Promise<void> {
	const { spawn } = await import("node:child_process");
	const { join } = await import("node:path");
	const { existsSync, readFileSync } = await import("node:fs");
	const root = tempRuntime();
	const pidFile = join(root, "pid");
	// The parent exits as Pi does after awaited shutdown handlers. It cannot own
	// a surviving child's escalation timer after that exit. Its fresh HOME holds
	// no package cache, so Bun would fetch the unmocked Pi peers from the network
	// before the mocks apply; --no-install makes a missing mock fail on stderr.
	const parent = spawn(process.execPath, ["--no-install", "-e", PARENT_EXIT, "--", root, pidFile, budgetFile, paneFile], { env: { PATH: "/usr/bin:/bin", HOME: root, TMPDIR: root }, stdio: ["ignore", "ignore", "pipe"] });
	let stderr = "";
	parent.stderr.on("data", (data) => { stderr += String(data); });
	const closed = new Promise<number | null>((resolve, reject) => { parent.once("close", resolve); parent.once("error", reject); });
	// Fail within the case's budget if startup or shutdown stalls. Cleanup must
	// finish before another case can observe this parent's close assertion.
	const deadline = setTimeout(() => parent.kill("SIGKILL"), 4000);
	try {
		const code = await closed;
		assert.equal(code, 0, stderr);
		assert.throws(() => process.kill(Number(readFileSync(pidFile, "utf8")), 0), { code: "ESRCH" }, "child must be gone after parent exit");
	} finally {
		clearTimeout(deadline);
		if (existsSync(pidFile)) {
			try { process.kill(Number(readFileSync(pidFile, "utf8")), "SIGKILL"); }
			catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
		}
	}
}

test("no SIGTERM-resistant faux bridge survives its parent shutdown and exit", { timeout: 20_000 }, async () => {
	const { resolve } = await import("node:path");
	const budgetFile = resolve(import.meta.dir, "../extensions/subagent/child-budget.ts");
	const paneFile = resolve(import.meta.dir, "../extensions/subagent/pane.ts");
	await parentExit(budgetFile, paneFile);
	const noEscalation = writeRuntimeCopy("pane.ts", 'if (failure) kill("SIGKILL");', 'if (failure) void failure;', [
		{ before: 'kill("SIGKILL");\n\t\t\t\tcloseBound', after: 'void failure;\n\t\t\t\tcloseBound' },
	]);
	await assert.rejects(parentExit(budgetFile, noEscalation), /child must be gone/);
	// The capture reads cancellation from the budget module it imports, so the
	// undrained budget needs a capture wired to that copy.
	const undrained = writeRuntimeCopy("child-budget.ts", "await Promise.allSettled(this.pending);", "void this.pending;");
	await assert.rejects(parentExit(undrained, writeRuntimeCopy("pane.ts", 'from "./child-budget.js"', `from ${JSON.stringify(undrained)}`)), /child must be gone/);
});

test("shared signal policy falls back to the child and reports failed delivery", async () => {
	const runtime = await import("../extensions/subagent/process-signal.js");
	const exercise = (signal: typeof runtime.signalProcessGroupOrChild) => {
		const original = process.kill;
		const calls: string[] = [];
		process.kill = (() => { calls.push("group"); throw new Error("group refused"); }) as typeof process.kill;
		try {
			const outcomes = signal({ pid: 42, kill() { calls.push("child"); return false; } }, "SIGTERM");
			assert.deepEqual(calls, process.platform === "win32" ? ["child"] : ["group", "child"], "signal policy must fall back to the child");
			assert.equal(outcomes.at(-1)?.ok, false);
			assert.equal(outcomes.at(-1)?.target, "child");
			assert.equal(outcomes.at(-1)?.error, "proc.kill returned false");
		} finally { process.kill = original; }
	};
	exercise(runtime.signalProcessGroupOrChild);
	const mutant = await importRuntimeCopy("process-signal.ts", "const ok = proc.kill(signal);", "const ok = false;") as typeof runtime;
	assert.throws(() => exercise(mutant.signalProcessGroupOrChild), /signal policy must fall back/);
});

async function cancelledEnqueue(runtime: typeof import("../extensions/subagent/pane.js")): Promise<void> {
	const { spyOn } = await import("bun:test");
	const fs = await import("node:fs");
	const { withChildBudget } = await import("../extensions/subagent/child-budget.js");
	const { writePaneRegistry } = await import("../extensions/subagent/tasks.js");
	const { paneSessionPath, inboxDir } = await import("../extensions/subagent/paths.js");
	const { PANE_LAUNCHER_VERSION } = await import("../extensions/subagent/types.js");
	const { testAgent, mockPiEvents } = await import("./single-agent-fixture.js");
	const root = tempRuntime();
	const cwd = process.cwd();
	const agent = { ...testAgent(), pane: true };
	const controller = new AbortController();
	await writePaneRegistry(root, { [agent.name]: { agent: agent.name, paneId: "%42", windowName: "agent:test", cwd, sessionFile: paneSessionPath(root, agent.name), promptFile: "prompt", launcherFile: "launcher", startedAt: "2026-10-01T00:00:00Z", launcherVersion: PANE_LAUNCHER_VERSION } });
	runtime.setPaneExecCaptureForTests(async (_command, args) => ({ code: 0, stdout: args.includes("#{pane_pid}") ? String(process.pid) : "%42", stderr: "" }));
	const mkdir = fs.promises.mkdir.bind(fs.promises);
	const spy = spyOn(fs.promises, "mkdir").mockImplementation((async (dir, options) => {
		const result = await mkdir(dir, options);
		if (String(dir) === inboxDir(root, agent.name)) controller.abort(new Error("cancel before enqueue"));
		return result;
	}) as typeof fs.promises.mkdir);
	const pi = mockPiEvents([]);
	try {
		const call = withChildBudget(pi, root, controller.signal, () => runtime.queuePersistentPaneTask(root, "parent", cwd, agent, "inspect", undefined, undefined, undefined, pi));
		await Promise.allSettled([call]);
		assert.deepEqual(fs.readdirSync(inboxDir(root, agent.name)), [], "cancelled enqueue must create no inbox task");
	} finally { spy.mockRestore(); runtime.setPaneExecCaptureForTests(); }
}

test("cancellation before inbox enqueue creates no task", async () => {
	const runtime = await import("../extensions/subagent/pane.js");
	await cancelledEnqueue(runtime);
	const mutant = await importRuntimeCopy("pane.ts", "childSignal()?.throwIfAborted();\n\tawait fs.promises.writeFile(taskFile, delegation,", "await fs.promises.writeFile(taskFile, delegation,") as typeof runtime;
	await assert.rejects(cancelledEnqueue(mutant), /cancelled enqueue must create no inbox task/);
});
