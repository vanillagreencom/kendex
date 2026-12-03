import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { test } from "bun:test";

const extension = fileURLToPath(new URL("../extensions/subagent/index.ts", import.meta.url));
const testPi = process.env.KENDEX_TEST_PI ?? fileURLToPath(new URL("../node_modules/.bin/pi", import.meta.url));

function running(pid: number): boolean {
	try {
		process.kill(pid, 0);
		return true;
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code === "ESRCH") return false;
		throw error;
	}
}

async function waitFor<T>(read: () => T | undefined, describe: () => string): Promise<T> {
	const deadline = Date.now() + 10_000;
	for (;;) {
		const answer = read();
		if (answer !== undefined) return answer;
		assert.ok(Date.now() < deadline, describe());
		await new Promise((resolve) => setTimeout(resolve, 25));
	}
}

type StopCase = "quit" | "startup" | "reload" | "disabled" | "unloaded" | "slow-hook" | "quit-pending" | "hidden-receipt" | "late-launch" | "retry" | "respawn";

type DispatchResult = { pid: number } & (
	| { kind: "result"; exitCode: number }
	| { kind: "error"; error: string }
);
type StartEvent = { pid: number; reason: string; sessionId: string; hasDelegate: boolean };

function readJson<T>(file: string): T | undefined {
	return existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) as T : undefined;
}

async function exerciseLaneStop(stopCase: StopCase): Promise<void> {
	const root = realpathSync(mkdtempSync(join(tmpdir(), "lane-stop-")));
	const socket = join(root, "tmux.sock");
	const worktree = join(root, "worktree");
	const agentDir = join(root, "pi");
	const fixture = join(root, "dispatch.ts");
	const registration = join(root, "agents.ts");
	const childFixture = join(root, "child.ts");
	const ready = join(root, "ready");
	const childReady = join(root, "child-ready");
	const dispatchRecord = join(root, "dispatch");
	const hookEntered = join(root, "hook-entered");
	const releaseHook = join(root, "release-hook");
	const suppressed = join(root, "split-stdout-suppressed");
	const stopReceipt = join(root, "stop-receipt");
	const stopTarget = join(root, "stop-target");
	const stopResult = join(root, "stop-result");
	const launcherWaiting = join(root, "launcher-waiting");
	const releaseLauncher = join(root, "release-launcher");
	const interrupt = join(root, "interrupt");
	const hiddenReceipt = stopCase === "hidden-receipt" || stopCase === "late-launch" || stopCase === "retry";
	const pendingQuit = stopCase === "quit-pending";
	const slowHook = stopCase === "slow-hook" || hiddenReceipt || pendingQuit;
	const traceStartup = stopCase === "startup";
	const realTmux = Bun.which("tmux");
	assert.ok(realTmux, "The fixture requires tmux");
	const stubBin = join(root, "bin");
	const env = {
		PATH: hiddenReceipt || traceStartup ? `${stubBin}:${process.env.PATH}` : process.env.PATH,
		TERM: "xterm-256color",
		HOME: join(root, "home"),
		PI_CODING_AGENT_DIR: agentDir,
		PI_OFFLINE: "1",
		XDG_CONFIG_HOME: join(root, "config"),
		XDG_CACHE_HOME: join(root, "cache"),
		XDG_DATA_HOME: join(root, "data"),
		XDG_STATE_HOME: join(root, "state"),
	};
	const tmux = (...args: string[]) => spawnSync(realTmux, ["-S", socket, ...args], { env, encoding: "utf8", timeout: 2_000 });
	const checked = (...args: string[]) => {
		const result = tmux(...args);
		assert.ifError(result.error);
		assert.equal(result.status, 0, result.stderr);
		return result.stdout.trim();
	};
	const screen = () => tmux("capture-pane", "-pt", "lane:").stdout;
	const panes = () => checked("list-panes", "-a", "-F", "#{pane_id}|#{pane_pid}|#{pane_title}|#{pane_current_path}")
		.split("\n")
		.map((line) => {
			const [id, pid, title, cwd] = line.split("|");
			return { id, pid: Number(pid), title, cwd };
		});
	try {
		mkdirSync(worktree);
		if (hiddenReceipt || traceStartup) {
			mkdirSync(stubBin);
			writeFileSync(join(stubBin, "tmux"), `#!/bin/bash
if [ "${hiddenReceipt}" = true ] && [ "\${1:-}" = split-window ] && [ ! -e ${JSON.stringify(suppressed + ".allow")} ]; then
	: > ${JSON.stringify(suppressed)}
	exec ${JSON.stringify(realTmux)} "$@" > /dev/null
fi
if [ "${traceStartup}" = true ] && [ "\${1:-}" = if-shell ]; then
	set -o pipefail
	${JSON.stringify(realTmux)} display-message -p -t "$4" '#{pane_id}|#{pid}|#{pane_pid}|#{pane_dead}' >> ${JSON.stringify(stopTarget)}
	${JSON.stringify(realTmux)} "$@" | tee -a ${JSON.stringify(stopReceipt)}
	status=$?
	printf '%s\\n' "$status" >> ${JSON.stringify(stopResult)}
	exit "$status"
fi
exec ${JSON.stringify(realTmux)} "$@"
`, { mode: 0o700 });
		}
		mkdirSync(join(agentDir, "agents"), { recursive: true });
		for (const agent of ["scout", "scout2"]) {
			writeFileSync(join(agentDir, "agents", `${agent}.md`), `---\nname: ${agent}\ndescription: Inspect the fixture\npane: true\n---\nInspect the fixture.\n`);
		}
		writeFileSync(join(agentDir, "models.json"), JSON.stringify({
			providers: {
				fixture: { baseUrl: "http://127.0.0.1:1", api: "openai-completions", apiKey: "fixture", models: [{ id: "fixture" }] },
			},
		}));
		const writeSettings = (enabled = true, installed = true) => writeFileSync(join(agentDir, "settings.json"), JSON.stringify({
			defaultProjectTrust: "never",
			extensions: installed ? [registration, childFixture] : [childFixture],
			kendex: { extensionManager: { config: { "@vanillagreen/pi-agents-tmux": { enabled, forceSessionBridgeForPanes: false } } } },
		}));
		writeSettings();
		writeFileSync(childFixture, `
import { renameSync, writeFileSync } from "node:fs";
export default function(pi) {
	if (!process.env.PI_SUBAGENT_CHILD_AGENT) return;
	const record = ${JSON.stringify(childReady)} + "-" + process.env.PI_SUBAGENT_CHILD_AGENT;
	pi.on("input", () => ({ action: "handled" }));
	pi.on("session_start", () => {
		writeFileSync(record + ".tmp", String(process.pid));
		renameSync(record + ".tmp", record);
	});
	pi.registerCommand("fixture-pane-ready", { handler: async () => {
		writeFileSync(record + ".interactive.tmp", String(process.pid));
		renameSync(record + ".interactive.tmp", record + ".interactive");
	} });
}
`);
		// Deliver one tool call locally. Pi owns the API and both sessions, and
		// the registered tool owns delegation and the pane launcher.
		writeFileSync(registration, `
import subagents from ${JSON.stringify(extension)};
export default function(pi) {
	subagents(new Proxy(pi, { get(api, key) {
		if (key !== "registerTool") return api[key];
		return (tool) => {
			if (tool.name === "subagent") globalThis[Symbol.for("fixture.delegate")] = tool.execute;
			return api.registerTool(tool);
		};
	} }));
}
`);
		writeFileSync(fixture, `
import { existsSync, renameSync, writeFileSync } from "node:fs";
export default function(pi) {
	pi.on("session_start", (event, ctx) => {
		const record = ${JSON.stringify(ready)};
		writeFileSync(record + ".tmp", JSON.stringify({ pid: process.pid, reason: event.reason, sessionId: ctx.sessionManager.getSessionId(), hasDelegate: pi.getAllTools().some((tool) => tool.name === "subagent") }));
		renameSync(record + ".tmp", record);
	});
	pi.registerCommand("fixture-delegate", { handler: async (args, ctx) => {
		const [agent, operation] = args.trim().split(" ");
		const record = ${JSON.stringify(dispatchRecord)} + "-" + agent;
		const controller = new AbortController();
		const poll = operation === "interrupt" ? setInterval(() => {
			if (existsSync(${JSON.stringify(interrupt)})) controller.abort();
		}, 25) : undefined;
		let outcome;
		try {
			const dispatch = globalThis[Symbol.for("fixture.delegate")];
			const result = await dispatch("fixture-" + agent, {
				agent, agentScope: "user", task: "Inspect the fixture.", paneOnly: true,
			}, controller.signal, undefined, ctx);
			outcome = { kind: "result", exitCode: result.details.results[0].exitCode };
		} catch (error) {
			outcome = { kind: "error", error: String(error) };
		} finally {
			if (poll) clearInterval(poll);
		}
		writeFileSync(record + ".tmp", JSON.stringify({ pid: process.pid, ...outcome }));
		renameSync(record + ".tmp", record);
	} });
}
`);
		const mainId = checked("-f", "/dev/null", "new-session", "-dP", "-F", "#{pane_id}",
			"-x", "160", "-y", "40", "-s", "lane", "-c", worktree,
			testPi, "-na", "-e", fixture, "--no-session");
		const initial = await waitFor(() => readJson<StartEvent>(ready), screen);
		const main = panes().find((pane) => pane.id === mainId);
		assert.ok(main);
		assert.equal(initial.pid, main.pid);
		const foreignId = checked("split-window", "-dP", "-F", "#{pane_id}", "-t", mainId, "-c", worktree, "sleep", "60");
		const foreign = panes().find((pane) => pane.id === foreignId);
		assert.ok(foreign);
		if (slowHook) {
			const hookScript = join(root, "after-split.sh");
			writeFileSync(hookScript, `#!/bin/bash
: > ${JSON.stringify(hookEntered)}
for (( remaining = 300; remaining > 0; remaining -= 1 )); do
	[[ ! -e ${JSON.stringify(releaseHook)} ]] || exit 0
	sleep 0.05
done
exit 1
`, { mode: 0o700 });
			checked("set-hook", "-g", "after-split-window", `run-shell '${hookScript}'`);
		}
		if (stopCase === "late-launch") {
			// Bash reads BASH_ENV before entering the generated launcher. Hold
			// only that launch, after tmux has created the pane but before it
			// can publish a receipt.
			const holdScript = join(root, "hold-launcher.sh");
			writeFileSync(holdScript, `
case "$0" in
*/launchers/scout.sh)
	printf '%s\\n' "$$" > ${JSON.stringify(launcherWaiting)}
	for (( remaining = 300; remaining > 0; remaining -= 1 )); do
		[[ ! -e ${JSON.stringify(releaseLauncher)} ]] || return 0
		sleep 0.05
	done
	exit 1
;;
esac
`);
			checked("set-environment", "-t", "lane", "BASH_ENV", holdScript);
		}

		const delegate = async (agent: string, interrupted = false) => {
			const record = `${dispatchRecord}-${agent}`;
			rmSync(record, { force: true });
			checked("send-keys", "-t", mainId, `/fixture-delegate ${agent}${interrupted ? " interrupt" : ""}`, "Enter");
			const result = await waitFor(() => readJson<DispatchResult>(record),
				() => `Delegation did not answer.\n${screen()}`);
			assert.equal(result.pid, main.pid);
			return result;
		};
		const delegatedPane = async (agent: string) => {
			const childFile = `${childReady}-${agent}`;
			const pid = await waitFor(() => existsSync(childFile) ? Number(readFileSync(childFile, "utf8")) : undefined,
				() => `Delegated Pi did not start.\n${screen()}`);
			const pane = panes().find((row) => row.pid === pid);
			assert.ok(pane, `Delegated Pi ${pid} has no pane`);
			if (stopCase === "startup") return pane;
			// Wait for the child's terminal to handle a command after startup.
			checked("send-keys", "-t", pane.id, "/fixture-pane-ready", "Enter");
			const interactive = `${childFile}.interactive`;
			const commandPid = await waitFor(() => existsSync(interactive) ? Number(readFileSync(interactive, "utf8")) : undefined,
				() => `Delegated Pi did not acknowledge input.\n${tmux("capture-pane", "-pt", pane.id).stdout}`);
			assert.equal(commandPid, pid);
			return pane;
		};

		const dispatching = pendingQuit ? undefined : delegate("scout", hiddenReceipt);
		if (pendingQuit) checked("send-keys", "-t", mainId, "/fixture-delegate scout", "Enter");
		if (slowHook) {
			await waitFor(() => existsSync(hookEntered) ? true : undefined, () => "The split did not reach the server's after hook");
			if (hiddenReceipt) {
				const barrier = stopCase === "late-launch" ? launcherWaiting : `${childReady}-scout`;
				await waitFor(() => existsSync(barrier) ? true : undefined, () => "The pane did not reach its startup barrier");
				assert.ok(existsSync(suppressed), "The split client did not withhold stdout");
				writeFileSync(interrupt, "");
			} else if (!pendingQuit) {
				// Exercise the interval between the two-second quit deadline
				// and the normal ten-second command deadline.
				await new Promise((resolve) => setTimeout(resolve, 2500));
				assert.ok(!existsSync(`${dispatchRecord}-scout`), "An ordinary split returned with its hook still held");
				writeFileSync(releaseHook, "");
			}
		}
		const dispatched = await dispatching;
		if (hiddenReceipt) assert.equal(dispatched?.kind, "error", JSON.stringify(dispatched));
		else if (!pendingQuit) assert.ok(dispatched?.kind === "result" && dispatched.exitCode === 0, JSON.stringify(dispatched));
		const child = stopCase === "late-launch" ? undefined : await delegatedPane("scout");
		if (hiddenReceipt) {
			const created = panes().filter((pane) => pane.id !== mainId && pane.id !== foreignId);
			assert.equal(created.length, 1, JSON.stringify(created));
			if (child) {
				assert.equal(created[0].pid, child.pid);
			} else {
				const waitingPid = await waitFor(() => {
					const line = existsSync(launcherWaiting) ? readFileSync(launcherWaiting, "utf8") : "";
					return line.endsWith("\n") ? Number(line.trim()) : undefined;
				}, () => "The launcher did not reach its startup barrier");
				assert.equal(created[0].pid, waitingPid);
				writeFileSync(releaseLauncher, "");
				await waitFor(() => !running(waitingPid) ? true : undefined, () => "A revoked launcher started after the split timeout");
				assert.ok(!existsSync(`${childReady}-scout`), "A revoked launcher started Pi");
			}
			writeFileSync(releaseHook, "");
		}
		const processGroup = (pid: number) => {
			const result = spawnSync("ps", ["-o", "pgid=", "-p", String(pid)], { env, encoding: "utf8", timeout: 2_000 });
			assert.ifError(result.error);
			assert.equal(result.status, 0, result.stderr);
			return Number(result.stdout.trim());
		};
		assert.equal(processGroup(main.pid), main.pid);
		if (child) {
			assert.notEqual(child.pid, main.pid);
			assert.equal(child.cwd, worktree);
			assert.ok(running(main.pid) && running(child.pid));
			assert.equal(processGroup(child.pid), child.pid);
		}

		if (stopCase === "reload" || stopCase === "disabled" || stopCase === "unloaded") {
			assert.ok(child);
			if (stopCase === "disabled") writeSettings(false);
			if (stopCase === "unloaded") writeSettings(true, false);
			const receipts = join(agentDir, "kendex", "sessions", initial.sessionId, "pi-agents-tmux", "pane-receipts");
			const liveReceipt = readdirSync(receipts).find((name) => name.startsWith(".pane-"));
			assert.ok(liveReceipt);
			const abandoned = join(agentDir, "kendex", "sessions", "abandoned", "pi-agents-tmux", "pane-receipts");
			if (stopCase === "reload") {
				mkdirSync(join(abandoned, ".pane-old.revoked"), { recursive: true });
				writeFileSync(join(abandoned, ".lane-cwd"), worktree);
				const receipt = join(abandoned, ".pane-old.revoked", "receipt");
				writeFileSync(receipt, "%100|100|100\n");
				const old = Date.now() / 1000 - 6 * 24 * 60 * 60;
				utimesSync(receipt, old, old);
			}
			checked("send-keys", "-t", mainId, "/reload", "Enter");
			const reloaded = await waitFor(() => {
				const current = readJson<StartEvent>(ready);
				return current?.reason === "reload" ? current : undefined;
			}, () => `Pi did not reload.\n${screen()}`);
			assert.equal(reloaded.pid, main.pid);
			assert.equal(reloaded.sessionId, initial.sessionId);
			assert.equal(reloaded.hasDelegate, stopCase === "reload");
			if (stopCase === "reload") {
				await waitFor(() => !existsSync(join(abandoned, ".pane-old.revoked")) ? true : undefined,
					() => "Reload left an expired receipt");
			}
			assert.ok(existsSync(join(receipts, liveReceipt, "receipt")), "Reload pruned a live pane receipt");
			assert.equal(panes().find((pane) => pane.id === child.id)?.pid, child.pid);
			assert.ok(running(child.pid), "The delegate exited during reload");
		}

		const survivors = [foreign];
		const owned = child ? [child] : [];
		if (stopCase === "retry") {
			assert.ok(child);
			rmSync(`${childReady}-scout`, { force: true });
			rmSync(`${childReady}-scout.interactive`, { force: true });
			// A second split can answer normally once the first hook is released.
			writeFileSync(suppressed + ".allow", "");
			const retry = await delegate("scout");
			assert.ok(retry.kind === "result" && retry.exitCode === 0, JSON.stringify(retry));
			assert.ok(!running(child.pid), "Retry left the first delegate running");
			const second = await delegatedPane("scout");
			assert.notEqual(second.pid, child.pid);
			owned.push(second);
			assert.equal(panes().length, 3);
		}
		if (stopCase === "respawn") {
			assert.ok(child);
			const second = await delegate("scout2");
			assert.ok(second.kind === "result" && second.exitCode === 0, JSON.stringify(second));
			owned.push(await delegatedPane("scout2"));
			// Leave the original record in the owner until shutdown checks it.
			checked("respawn-pane", "-k", "-t", child.id, "sleep", "60");
			const replacement = panes().find((pane) => pane.id === child.id);
			assert.ok(replacement);
			assert.notEqual(replacement.pid, child.pid);
			await waitFor(() => !running(child.pid) ? true : undefined, () => "Respawn did not retire the original delegate");
			assert.ok(running(replacement.pid));
			survivors.push(replacement);
		}

		// The native lane stop sends TERM to its recorded group leader. Only
		// this pane's root is in that group in the fixture.
		if (pendingQuit) assert.ok(!existsSync(`${dispatchRecord}-scout`), "Delegation returned before the quit probe");
		process.kill(main.pid, "SIGTERM");
		await waitFor(() => !running(main.pid) ? true : undefined, () => "The recorded Pi survived SIGTERM");
		for (const pane of owned) {
			const present = running(pane.pid);
			const state = present ? spawnSync("ps", ["-o", "stat=", "-p", String(pane.pid)], { env, encoding: "utf8", timeout: 2_000 }).stdout.trim() : "";
			if (traceStartup) {
				const target = readFileSync(stopTarget, "utf8").trim();
				const receipt = readFileSync(stopReceipt, "utf8").trim();
				const result = readFileSync(stopResult, "utf8").trim();
				console.log(`startup-stop target=${JSON.stringify(target)} receipt=${JSON.stringify(receipt)} result=${JSON.stringify(result)} process=${state || "gone"}`);
				assert.equal(result, "0");
				if (target) {
					const [id, , pid] = target.split("|");
					assert.equal(id, pane.id);
					assert.equal(Number(pid), pane.pid);
				}
			}
			if (present) {
				assert.ok(state.startsWith("Z") || (!state && !running(pane.pid)),
					`Delegated Pi ${pane.pid} survived its parent's stop (${state}). ${JSON.stringify(panes())}`);
			}
		}
		assert.deepEqual(panes().map((pane) => pane.pid).sort(), survivors.map((pane) => pane.pid).sort());
		for (const pane of survivors) assert.ok(running(pane.pid), `Unowned pane ${pane.id} stopped`);
	} finally {
		if (slowHook) writeFileSync(releaseHook, "");
		if (stopCase === "late-launch") writeFileSync(releaseLauncher, "");
		const held = tmux("list-panes", "-a", "-F", "#{pane_pid}").stdout.trim();
		tmux("kill-server");
		for (const pid of held.split("\n").filter(Boolean).map(Number)) {
			await waitFor(() => !running(pid) ? true : undefined, () => `Test pane process ${pid} outlived tmux teardown`);
		}
		rmSync(root, { recursive: true, force: true });
	}
}

for (const [name, stopCase] of [
	["stopping the recorded Pi ends its delegated pane", "quit"],
	["stopping Pi at its delegate's startup barrier ends the delegate", "startup"],
	["reloading Pi preserves a delegated pane through the next stop", "reload"],
	["disabling agents on reload preserves eventual pane shutdown", "disabled"],
	["unloading the package leaves pane shutdown reachable", "unloaded"],
	["an ordinary split succeeds when its tmux hook outlasts the quit deadline", "slow-hook"],
	["quitting Pi cancels a split while its tmux hook is held", "quit-pending"],
	["an interrupted tmux split with no stdout recovers its delegated pane", "hidden-receipt"],
	["an interrupted tmux split revokes a launcher that has not started Pi", "late-launch"],
	["retrying a split replaces the unregistered delegate without duplication", "retry"],
	["stopping Pi preserves a replacement in a delegated pane slot", "respawn"],
] as const) {
	test(name, () => exerciseLaneStop(stopCase), 40_000);
}
