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

test("stopping the recorded Pi ends its delegated pane", async () => {
	const root = realpathSync(mkdtempSync(join(tmpdir(), "lane-stop-")));
	const socket = join(root, "tmux.sock");
	const worktree = join(root, "worktree");
	const agentDir = join(root, "pi");
	const fixture = join(root, "dispatch.ts");
	const childFixture = join(root, "child.ts");
	const ready = join(root, "ready");
	const childReady = join(root, "child-ready");
	const queued = join(root, "dispatch.json");
	const env = {
		PATH: process.env.PATH,
		TERM: "xterm-256color",
		HOME: join(root, "home"),
		PI_CODING_AGENT_DIR: agentDir,
		PI_OFFLINE: "1",
		XDG_CONFIG_HOME: join(root, "config"),
		XDG_CACHE_HOME: join(root, "cache"),
		XDG_DATA_HOME: join(root, "data"),
		XDG_STATE_HOME: join(root, "state"),
	};
	const tmux = (...args: string[]) => spawnSync("tmux", ["-S", socket, ...args], { env, encoding: "utf8", timeout: 2_000 });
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
		mkdirSync(join(agentDir, "agents"), { recursive: true });
		writeFileSync(join(agentDir, "agents", "scout.md"), "---\nname: scout\ndescription: Inspect the fixture\npane: true\n---\nInspect the fixture.\n");
		writeFileSync(join(agentDir, "models.json"), JSON.stringify({
			providers: {
				fixture: { baseUrl: "http://127.0.0.1:1", api: "openai-completions", apiKey: "fixture", models: [{ id: "fixture" }] },
			},
		}));
		writeFileSync(join(agentDir, "settings.json"), JSON.stringify({
			extensions: [extension, childFixture],
			kendex: { extensionManager: { config: { "@vanillagreen/pi-agents-tmux": { forceSessionBridgeForPanes: false } } } },
		}));
		writeFileSync(childFixture, `
import { renameSync, writeFileSync } from "node:fs";
export default function(pi) {
	pi.on("input", () => ({ action: "handled" }));
	pi.on("session_start", () => {
		const record = ${JSON.stringify(childReady)};
		writeFileSync(record + ".tmp", String(process.pid));
		renameSync(record + ".tmp", record);
	});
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
	pi.on("session_start", () => writeFileSync(${JSON.stringify(ready)}, ""));
	pi.registerCommand("fixture-delegate", { handler: async (_args, ctx) => {
		const result = await dispatch("fixture", {
			agent: "scout", agentScope: "user", task: "Inspect the fixture.", paneOnly: true,
		}, undefined, undefined, ctx);
		const record = ${JSON.stringify(queued)};
		writeFileSync(record + ".tmp", JSON.stringify({ pid: process.pid, result }));
		renameSync(record + ".tmp", record);
	} });
}
`);
		const mainId = checked("-f", "/dev/null", "new-session", "-dP", "-F", "#{pane_id}",
			"-x", "160", "-y", "40", "-s", "lane", "-c", worktree,
			testPi, "-na", "-ne", "-e", fixture, "--no-session");
		await waitFor(() => existsSync(ready) ? true : undefined, screen);
		checked("send-keys", "-t", mainId, "/fixture-delegate", "Enter");
		const dispatched = await waitFor(() => existsSync(queued) ? JSON.parse(readFileSync(queued, "utf8")) : undefined,
			() => `Delegation did not answer.\n${screen()}`);
		assert.equal(dispatched.result.details.results[0].exitCode, 0, JSON.stringify(dispatched.result));
		const before = panes();
		const main = before.find((pane) => pane.id === mainId);
		assert.ok(main, JSON.stringify({ mainId, before }));
		assert.equal(dispatched.pid, main.pid);
		const child = await waitFor(() => panes().find((pane) => pane.title === "agent:scout"),
			() => `Delegated Pi did not reach its own pane.\n${screen()}`);
		const childPid = await waitFor(() => existsSync(childReady) ? Number(readFileSync(childReady, "utf8")) : undefined,
			() => `Delegated Pi did not start.\n${tmux("capture-pane", "-pt", child.id).stdout}`);
		assert.equal(child.pid, childPid);
		const foreignId = checked("split-window", "-dP", "-F", "#{pane_id}", "-t", mainId, "-c", worktree, "sleep", "60");
		const foreign = panes().find((pane) => pane.id === foreignId)!;
		assert.notEqual(child.pid, main.pid);
		assert.equal(child.cwd, worktree);
		assert.ok(running(main.pid) && running(child.pid));
		const processGroup = (pid: number) => {
			const result = spawnSync("ps", ["-o", "pgid=", "-p", String(pid)], { env, encoding: "utf8", timeout: 2_000 });
			assert.ifError(result.error);
			assert.equal(result.status, 0, result.stderr);
			return Number(result.stdout.trim());
		};
		assert.equal(processGroup(main.pid), main.pid);
		assert.equal(processGroup(child.pid), child.pid);

		// The native lane stop sends TERM to its recorded group leader. Only
		// this pane's root is in that group in the fixture.
		process.kill(main.pid, "SIGTERM");
		await waitFor(() => !running(main.pid) ? true : undefined, () => "The recorded Pi survived SIGTERM");
		assert.ok(!running(child.pid), "The delegated Pi survived its parent's stop");
		assert.deepEqual(panes().map((pane) => pane.id), [foreign.id]);
		assert.ok(running(foreign.pid));
	} finally {
		const held = tmux("list-panes", "-a", "-F", "#{pane_pid}").stdout.trim();
		tmux("kill-server");
		for (const pid of held.split("\n").filter(Boolean).map(Number)) {
			await waitFor(() => !running(pid) ? true : undefined, () => `Test pane process ${pid} outlived tmux teardown`);
		}
		rmSync(root, { recursive: true, force: true });
	}
}, 40_000);
