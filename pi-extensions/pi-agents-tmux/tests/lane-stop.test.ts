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

type StopCase = "quit" | "startup" | "reload" | "disabled" | "unloaded" | "slow-hook" | "quit-pending" | "hidden-receipt" | "late-launch" | "retry" | "respawn" | "terminal-loss" | "exact-name" | "expired-receipt" | "registry-stop";

type DispatchResult = { pid: number } & (
	| { kind: "result"; exitCode: number }
	| { kind: "stopped"; paneId: string }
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
	const inputReady = join(root, "input-ready");
	const childReady = join(root, "child-ready");
	const dispatchRecord = join(root, "dispatch");
	const hookEntered = join(root, "hook-entered");
	const releaseHook = join(root, "release-hook");
	const suppressed = join(root, "split-stdout-suppressed");
	const stopReceipt = join(root, "stop-receipt");
	const stopTarget = join(root, "stop-target");
	const stopResult = join(root, "stop-result");
	const stopTargets = join(root, "stop-targets");
	const verifyEntered = join(root, "verify-entered");
	const releaseVerify = join(root, "release-verify");
	const splitClient = join(root, "split-client");
	const quitReadback = join(root, "quit-readback");
	const terminalPrepared = join(root, "terminal-prepared");
	const terminalTrigger = join(root, "terminal-trigger");
	const terminalArmed = join(root, "terminal-armed");
	const terminalExit = join(root, "terminal-exit");
	const launcherWaiting = join(root, "launcher-waiting");
	const releaseLauncher = join(root, "release-launcher");
	const interrupt = join(root, "interrupt");
	const hiddenReceipt = stopCase === "hidden-receipt" || stopCase === "late-launch" || stopCase === "retry";
	const pendingQuit = stopCase === "quit-pending";
	const terminalLoss = stopCase === "terminal-loss";
	const traceStartup = stopCase === "startup";
	const instrumentTmux = hiddenReceipt || traceStartup || pendingQuit || terminalLoss;
	const slowHook = stopCase === "slow-hook" || hiddenReceipt || pendingQuit;
	const realTmux = Bun.which("tmux");
	assert.ok(realTmux, "The fixture requires tmux");
	const stubBin = join(root, "bin");
	const env = {
		PATH: instrumentTmux ? `${stubBin}:${process.env.PATH}` : process.env.PATH,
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
		if (instrumentTmux) {
			mkdirSync(stubBin);
			writeFileSync(join(stubBin, "tmux"), `#!/bin/bash
option_offset=0
if [ "\${1:-}" = "-S" ]; then option_offset=2; fi
command_index=$((option_offset + 1))
tmux_command="\${!command_index}"
if [ "${pendingQuit}" = true ] && [ "$tmux_command" = split-window ]; then
	printf '%s\\n' "$$" > ${JSON.stringify(splitClient)}
fi
if [ "${traceStartup}" = true ] && [ "$tmux_command" = display-message ] && [[ "\${!#}" = *'#{pane_dead}' ]]; then
	: > ${JSON.stringify(verifyEntered)}
	for (( remaining = 200; remaining > 0; remaining -= 1 )); do
		[[ ! -e ${JSON.stringify(releaseVerify)} ]] || break
		sleep 0.025
	done
fi
if [ "${hiddenReceipt}" = true ] && [ "$tmux_command" = split-window ] && [ ! -e ${JSON.stringify(suppressed + ".allow")} ]; then
	: > ${JSON.stringify(suppressed)}
	exec ${JSON.stringify(realTmux)} "$@" > /dev/null
fi
if [ "${traceStartup || terminalLoss}" = true ] && [ "$tmux_command" = if-shell ]; then
	set -o pipefail
	target_index=$((option_offset + 4))
	printf '%s\\n' "\${!target_index}" >> ${JSON.stringify(stopTargets)}
	${JSON.stringify(realTmux)} display-message -p -t "\${!target_index}" '#{pane_id}|#{pid}|#{pane_pid}|#{pane_dead}' >> ${JSON.stringify(stopTarget)}
	${JSON.stringify(realTmux)} "$@" | tee -a ${JSON.stringify(stopReceipt)}
	status=$?
	printf '%s\\n' "$status" >> ${JSON.stringify(stopResult)}
	exit "$status"
fi
exec ${JSON.stringify(realTmux)} "$@"
`, { mode: 0o700 });
		}
		mkdirSync(join(agentDir, "agents"), { recursive: true });
		for (const agent of ["scout", "scout2", "scout+2", "scout_2"]) {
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
import { readFileSync, writeFileSync } from "node:fs";
export default function(pi) {
	subagents(new Proxy(pi, { get(api, key) {
		if (key !== "registerTool") return api[key];
		return (tool) => {
			if (tool.name === "subagent") globalThis[Symbol.for("fixture.delegate")] = tool.execute;
			if (tool.name === "stop_subagent") globalThis[Symbol.for("fixture.stop")] = tool.execute;
			return api.registerTool(tool);
		};
	} }));
	if (${pendingQuit}) {
		// Observe quit after the owner's handler and before the child budget
		// registers its own shutdown handler during the delegate call.
		pi.on("session_shutdown", (event) => {
			if (event.reason !== "quit") return;
			const pid = Number(readFileSync(${JSON.stringify(splitClient)}, "utf8"));
			let alive = true;
			try { process.kill(pid, 0); } catch (error) { if (error.code === "ESRCH") alive = false; else throw error; }
			writeFileSync(${JSON.stringify(quitReadback)}, JSON.stringify({ pid, alive }));
		});
	}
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
	pi.registerCommand("fixture-input-ready", { handler: async () => writeFileSync(${JSON.stringify(inputReady)}, "") });
	if (${terminalLoss}) {
		pi.registerCommand("fixture-terminal-loss", { handler: async () => {
			process.once("exit", (code) => writeFileSync(${JSON.stringify(terminalExit)}, String(code)));
			const wait = setInterval(() => {
				if (!existsSync(${JSON.stringify(terminalTrigger)})) return;
				clearInterval(wait);
				// Isolate terminal loss from Pi's ordinary signal-quit path.
				process.removeAllListeners("SIGHUP");
				process.on("SIGHUP", () => {});
				setInterval(() => process.stdout.write("fixture terminal write\\n"), 25);
				writeFileSync(${JSON.stringify(terminalArmed)}, "");
			}, 25);
			writeFileSync(${JSON.stringify(terminalPrepared)}, "");
		} });
	}
	pi.registerCommand("fixture-delegate", { handler: async (args, ctx) => {
		const [agent, operation] = args.trim().split(" ");
		const record = ${JSON.stringify(dispatchRecord)} + "-" + agent;
		const controller = new AbortController();
		const poll = operation === "interrupt" ? setInterval(() => {
			if (existsSync(${JSON.stringify(interrupt)})) controller.abort();
		}, 25) : undefined;
		let outcome;
		try {
			if (operation === "stop") {
				const stop = globalThis[Symbol.for("fixture.stop")];
				const result = await stop("fixture-stop-" + agent, { agent }, controller.signal, undefined, ctx);
				outcome = { kind: "stopped", paneId: result.details.paneId };
			} else {
				const dispatch = globalThis[Symbol.for("fixture.delegate")];
				const result = await dispatch("fixture-" + agent, {
					agent, agentScope: "user", task: "Inspect the fixture.", paneOnly: true,
				}, controller.signal, undefined, ctx);
				outcome = { kind: "result", exitCode: result.details.results[0].exitCode };
			}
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

		const delegate = async (agent: string, operation?: "interrupt" | "stop") => {
			const record = `${dispatchRecord}-${agent}`;
			rmSync(record, { force: true });
			checked("send-keys", "-t", mainId, `/fixture-delegate ${agent}${operation ? " " + operation : ""}`, "Enter");
			const result = await waitFor(() => readJson<DispatchResult>(record),
				() => `Delegation did not answer.\n${screen()}`);
			assert.equal(result.pid, main.pid);
			return result;
		};
		const waitForReloadedInput = async () => {
			rmSync(inputReady, { force: true });
			// session_start can precede the restored editor's input handler.
			let nextAttempt = 0;
			await waitFor(() => {
				if (existsSync(inputReady)) return true;
				if (performance.now() >= nextAttempt) {
					nextAttempt = performance.now() + 200;
					checked("send-keys", "-t", mainId, "C-u", "/fixture-input-ready", "Enter");
				}
				return undefined;
			}, () => `Reloaded Pi did not accept input.\n${screen()}`);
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

		const firstAgent = stopCase === "exact-name" ? "scout+2" : "scout";
		const dispatching = pendingQuit ? undefined : delegate(firstAgent, hiddenReceipt ? "interrupt" : undefined);
		if (pendingQuit) checked("send-keys", "-t", mainId, "/fixture-delegate scout", "Enter");
		if (traceStartup) {
			await waitFor(() => existsSync(verifyEntered) ? true : undefined, () => "The launcher receipt did not reach parent verification");
			assert.ok(!existsSync(`${childReady}-scout`), "Pi started before the parent verified the receipt");
			writeFileSync(releaseVerify, "");
		}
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
		const child = stopCase === "late-launch" ? undefined : await delegatedPane(firstAgent);
		const receipts = join(agentDir, "kendex", "sessions", initial.sessionId, "pi-agents-tmux", "pane-receipts");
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
				assert.ok(!readdirSync(receipts).some((name) => name.startsWith(".pane-")), "The revoked token was not retired");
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
			const launch = readdirSync(receipts).find((name) => name.startsWith(".pane-"));
			assert.ok(launch);
			const old = Date.now() / 1000 - 6 * 24 * 60 * 60;
			for (const file of readdirSync(join(receipts, launch))) utimesSync(join(receipts, launch, file), old, old);
			checked("send-keys", "-t", mainId, "/reload", "Enter");
			await waitFor(() => readJson<StartEvent>(ready)?.reason === "reload" ? true : undefined, screen);
			await waitFor(() => !existsSync(join(receipts, launch)) ? true : undefined, () => "Reload retained the expired receipt");
			assert.ok(running(child.pid), "Retention stopped the unregistered live delegate");
			await waitForReloadedInput();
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
		if (stopCase === "expired-receipt") {
			assert.ok(child);
			const launch = readdirSync(receipts).find((name) => name.startsWith(".pane-"));
			assert.ok(launch);
			const old = Date.now() / 1000 - 6 * 24 * 60 * 60;
			for (const file of readdirSync(join(receipts, launch))) utimesSync(join(receipts, launch, file), old, old);
			checked("kill-pane", "-t", child.id);
			await waitFor(() => !running(child.pid) ? true : undefined, () => "The original delegate stayed alive");
			checked("send-keys", "-t", mainId, "/reload", "Enter");
			await waitFor(() => readJson<StartEvent>(ready)?.reason === "reload" ? true : undefined, screen);
			await waitFor(() => !existsSync(join(receipts, launch)) ? true : undefined, () => "Reload retained the expired receipt");
			await waitForReloadedInput();
			rmSync(`${childReady}-scout`, { force: true });
			rmSync(`${childReady}-scout.interactive`, { force: true });
			const retry = await delegate("scout");
			assert.ok(retry.kind === "result" && retry.exitCode === 0, JSON.stringify(retry));
			const second = await delegatedPane("scout");
			assert.notEqual(second.pid, child.pid);
			owned.push(second);
		}
		if (stopCase === "exact-name") {
			assert.ok(child);
			// Both names map to scout_2.jsonl. Their launch ownership is independent.
			const second = await delegate("scout_2");
			assert.equal(panes().find((pane) => pane.id === child.id)?.pid, child.pid, "Launching the second exact name stopped the first");
			assert.ok(second.kind === "result" && second.exitCode === 0, JSON.stringify(second));
			owned.push(await delegatedPane("scout_2"));
			assert.ok(running(child.pid), "Launching the second exact name stopped the first");
		}
		if (terminalLoss) {
			assert.ok(child);
			const second = await delegate("scout2");
			assert.ok(second.kind === "result" && second.exitCode === 0, JSON.stringify(second));
			owned.push(await delegatedPane("scout2"));
			checked("kill-pane", "-t", child.id);
			await waitFor(() => !running(child.pid) ? true : undefined, () => "The first owned pane stayed alive");
			checked("send-keys", "-t", mainId, "/fixture-terminal-loss", "Enter");
			await waitFor(() => existsSync(terminalPrepared) ? true : undefined, () => `Terminal-loss command did not prepare.\n${screen()}`);
			writeSettings(true, false);
			checked("send-keys", "-t", mainId, "/reload", "Enter");
			await waitFor(() => {
				const reloaded = readJson<StartEvent>(ready);
				return reloaded?.reason === "reload" && !reloaded.hasDelegate ? true : undefined;
			}, screen);
			writeFileSync(terminalTrigger, "");
			await waitFor(() => existsSync(terminalArmed) ? true : undefined, () => `Terminal-loss writer did not arm.\n${screen()}`);
			checked("kill-pane", "-t", mainId);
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
		if (stopCase === "registry-stop") {
			assert.ok(child);
			const registryFile = join(receipts, "..", "panes.json");
			const registry = JSON.parse(readFileSync(registryFile, "utf8"));
			registry.scout.launcherVersion--;
			writeFileSync(registryFile, JSON.stringify(registry));
			rmSync(`${childReady}-scout`, { force: true });
			rmSync(`${childReady}-scout.interactive`, { force: true });
			const recycled = await delegate("scout");
			assert.ok(recycled.kind === "result" && recycled.exitCode === 0, JSON.stringify(recycled));
			const replacement = await delegatedPane("scout");
			assert.notEqual(replacement.pid, child.pid);
			assert.ok(!running(child.pid), "Launcher recycle left the original delegate running");
			const stopped = await delegate("scout", "stop");
			assert.deepEqual(stopped, { pid: main.pid, kind: "stopped", paneId: replacement.id });
			assert.ok(!running(replacement.pid), "Explicit stop left the recycled delegate running");
		}

		// The native lane stop sends TERM to its recorded group leader. Only
		// this pane's root is in that group in the fixture.
		const quitAt = performance.now();
		if (pendingQuit) {
			assert.ok(!existsSync(`${dispatchRecord}-scout`), "Delegation returned before the quit probe");
			const pid = Number(readFileSync(splitClient, "utf8"));
			assert.ok(running(pid), "The split client was gone before quit");
			process.kill(main.pid, "SIGTERM");
			const readback = await waitFor(() => readJson<{ pid: number; alive: boolean }>(quitReadback), screen);
			assert.deepEqual(readback, { pid, alive: false }, "Quit did not cancel the held split client");
			assert.ok(performance.now() - quitAt < 6_000, "The held client reached the ordinary split deadline");
			assert.ok(!existsSync(releaseHook), "The split hook was released before cancellation");
		} else if (!terminalLoss) {
			process.kill(main.pid, "SIGTERM");
		}
		await waitFor(() => !running(main.pid) ? true : undefined, () => "The recorded Pi survived its stop");
		if (terminalLoss) {
			assert.equal(readFileSync(terminalExit, "utf8"), "129", "Pi did not take its terminal-loss exit");
			const guards = readFileSync(stopResult, "utf8").trim().split("\n");
			const targets = readFileSync(stopTargets, "utf8").trim().split("\n");
			console.log(`terminal-loss-exit targets=${targets.join(",")} guard-statuses=${guards.join(",")}`);
			assert.deepEqual(targets, owned.map((pane) => pane.id), "The stale target and the live pane did not get independent guards");
		}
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
		if (traceStartup) writeFileSync(releaseVerify, "");
		if (slowHook) writeFileSync(releaseHook, "");
		if (stopCase === "late-launch") writeFileSync(releaseLauncher, "");
		const held = tmux("list-panes", "-a", "-F", "#{pane_pid}").stdout.trim();
		const terminalParent = terminalLoss ? readJson<StartEvent>(ready)?.pid : undefined;
		if (terminalParent && running(terminalParent)) process.kill(terminalParent, "SIGKILL");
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
	["terminal loss stops a live delegate after a stale pane on synchronous exit", "terminal-loss"],
	["agent names with the same sanitized filename keep independent ownership", "exact-name"],
	["retry after retention expires a dead pane receipt starts a fresh delegate", "expired-receipt"],
	["launcher recycle and explicit stop confirm the original delegate exited", "registry-stop"],
] as const) {
	test(name, () => exerciseLaneStop(stopCase), 40_000);
}
