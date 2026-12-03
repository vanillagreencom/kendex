import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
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

type StopCase = "quit" | "reload" | "slow-hook" | "hidden-receipt" | "late-launch" | "respawn";

type DispatchResult = { pid: number } & (
	| { kind: "result"; exitCode: number }
	| { kind: "error"; error: string }
);
type StartEvent = { pid: number; reason: string; sessionId: string };

function readJson<T>(file: string): T | undefined {
	return existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) as T : undefined;
}

async function exerciseLaneStop(stopCase: StopCase): Promise<void> {
	const root = realpathSync(mkdtempSync(join(tmpdir(), "lane-stop-")));
	const socket = join(root, "tmux.sock");
	const worktree = join(root, "worktree");
	const agentDir = join(root, "pi");
	const fixture = join(root, "dispatch.ts");
	const childFixture = join(root, "child.ts");
	const ready = join(root, "ready");
	const childReady = join(root, "child-ready");
	const dispatchRecord = join(root, "dispatch");
	const hookEntered = join(root, "hook-entered");
	const releaseHook = join(root, "release-hook");
	const suppressed = join(root, "split-stdout-suppressed");
	const launcherWaiting = join(root, "launcher-waiting");
	const releaseLauncher = join(root, "release-launcher");
	const hiddenReceipt = stopCase === "hidden-receipt" || stopCase === "late-launch";
	const slowHook = stopCase === "slow-hook" || hiddenReceipt;
	const realTmux = Bun.which("tmux");
	assert.ok(realTmux, "The fixture requires tmux");
	const stubBin = join(root, "bin");
	const env = {
		PATH: hiddenReceipt ? `${stubBin}:${process.env.PATH}` : process.env.PATH,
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
		if (hiddenReceipt) {
			mkdirSync(stubBin);
			writeFileSync(join(stubBin, "tmux"), `#!/bin/bash
if [ "\${1:-}" = split-window ]; then
	: > ${JSON.stringify(suppressed)}
	exec ${JSON.stringify(realTmux)} "$@" > /dev/null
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
		writeFileSync(join(agentDir, "settings.json"), JSON.stringify({
			defaultProjectTrust: "never",
			extensions: [extension, childFixture],
			kendex: { extensionManager: { config: { "@vanillagreen/pi-agents-tmux": { forceSessionBridgeForPanes: false } } } },
		}));
		writeFileSync(childFixture, `
import { renameSync, writeFileSync } from "node:fs";
export default function(pi) {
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
		writeFileSync(fixture, `
import { renameSync, writeFileSync } from "node:fs";
import subagents from ${JSON.stringify(extension)};
export default function(pi) {
	let dispatch;
	subagents(new Proxy(pi, { get(api, key) {
		if (key !== "registerTool") return api[key];
		return (tool) => {
			if (tool.name === "subagent") dispatch = tool.execute;
			return api.registerTool(tool);
		};
	} }));
	pi.on("session_start", (event, ctx) => {
		const record = ${JSON.stringify(ready)};
		writeFileSync(record + ".tmp", JSON.stringify({ pid: process.pid, reason: event.reason, sessionId: ctx.sessionManager.getSessionId() }));
		renameSync(record + ".tmp", record);
	});
	pi.registerCommand("fixture-delegate", { handler: async (args, ctx) => {
		const agent = args.trim();
		const record = ${JSON.stringify(dispatchRecord)} + "-" + agent;
		let outcome;
		try {
			const result = await dispatch("fixture-" + agent, {
				agent, agentScope: "user", task: "Inspect the fixture.", paneOnly: true,
			}, undefined, undefined, ctx);
			outcome = { kind: "result", exitCode: result.details.results[0].exitCode };
		} catch (error) {
			outcome = { kind: "error", error: String(error) };
		}
		writeFileSync(record + ".tmp", JSON.stringify({ pid: process.pid, ...outcome }));
		renameSync(record + ".tmp", record);
	} });
}
`);
		const mainId = checked("-f", "/dev/null", "new-session", "-dP", "-F", "#{pane_id}",
			"-x", "160", "-y", "40", "-s", "lane", "-c", worktree,
			testPi, "-na", "-ne", "-e", fixture, "--no-session");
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

		const delegate = async (agent: string) => {
			checked("send-keys", "-t", mainId, `/fixture-delegate ${agent}`, "Enter");
			const result = await waitFor(() => readJson<DispatchResult>(`${dispatchRecord}-${agent}`),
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
			// Wait for the child's terminal to handle a command after startup.
			checked("send-keys", "-t", pane.id, "/fixture-pane-ready", "Enter");
			const interactive = `${childFile}.interactive`;
			const commandPid = await waitFor(() => existsSync(interactive) ? Number(readFileSync(interactive, "utf8")) : undefined,
				() => `Delegated Pi did not acknowledge input.\n${tmux("capture-pane", "-pt", pane.id).stdout}`);
			assert.equal(commandPid, pid);
			return pane;
		};

		const dispatched = await delegate("scout");
		if (slowHook) {
			// This fixture makes one split after installing the blocking hook.
			assert.equal(dispatched.kind, "error", JSON.stringify(dispatched));
			assert.ok(existsSync(hookEntered), "The split did not reach the server's after hook");
			if (hiddenReceipt) assert.ok(existsSync(suppressed), "The split client did not withhold stdout");
		} else {
			assert.ok(dispatched.kind === "result" && dispatched.exitCode === 0, JSON.stringify(dispatched));
		}
		const child = stopCase === "late-launch" ? undefined : await delegatedPane("scout");
		if (slowHook) {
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

		if (stopCase === "reload") {
			assert.ok(child);
			checked("send-keys", "-t", mainId, "/reload", "Enter");
			const reloaded = await waitFor(() => {
				const current = readJson<StartEvent>(ready);
				return current?.reason === "reload" ? current : undefined;
			}, () => `Pi did not reload.\n${screen()}`);
			assert.equal(reloaded.pid, main.pid);
			assert.equal(reloaded.sessionId, initial.sessionId);
			assert.equal(panes().find((pane) => pane.id === child.id)?.pid, child.pid);
			assert.ok(running(child.pid), "The delegate exited during reload");
		}

		const survivors = [foreign];
		const owned = child ? [child] : [];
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
		process.kill(main.pid, "SIGTERM");
		await waitFor(() => !running(main.pid) ? true : undefined, () => "The recorded Pi survived SIGTERM");
		for (const pane of owned) {
			assert.ok(!running(pane.pid), `Delegated Pi ${pane.pid} survived its parent's stop. ${JSON.stringify(panes())}`);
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
	["reloading Pi preserves a delegated pane through the next stop", "reload"],
	["a timed-out tmux split keeps its delegated pane owned through stop", "slow-hook"],
	["a timed-out tmux split with no stdout recovers its delegated pane", "hidden-receipt"],
	["a timed-out tmux split revokes a launcher that has not started Pi", "late-launch"],
	["stopping Pi preserves a replacement in a delegated pane slot", "respawn"],
] as const) {
	test(name, () => exerciseLaneStop(stopCase), 40_000);
}
