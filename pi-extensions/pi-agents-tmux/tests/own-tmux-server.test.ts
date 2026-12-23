// The suite's tmux world, set up in tests/preload.ts: a pane title set
// through the real code path lands on the server this run started, never on
// another test-owned server, and a child spawned with the default
// environment carries the same values this process holds. A scratch server
// plays the launching shell's server so both rows use stable panes owned by
// this test.
import { test } from "bun:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ensurePersistentPane, PI_SUBAGENT_DEPTH_ENV, PI_SUBAGENT_ENTRY_ENV, setCurrentTmuxPaneTitle, setPaneExecCaptureForTests } from "../extensions/subagent/pane.js";
import { clearPackageConfigCache } from "../extensions/subagent/package-config.js";
import { paneSessionPath } from "../extensions/subagent/paths.js";
import { cleanupTempRuntimes, importRuntimeCopy, tempRuntime } from "./browser-fixture.js";
import { testAgent } from "./single-agent-fixture.js";
import { after } from "node:test";

after(cleanupTempRuntimes);

interface TmuxWorld {
	socket: string;
	TMUX: string;
	TMUX_PANE: string;
}

function tmuxAt(socket: string, args: string[]): string {
	const result = spawnSync("tmux", ["-S", socket, ...args], { encoding: "utf8" });
	assert.equal(result.status, 0, `tmux -S ${socket} ${args.join(" ")}: ${result.stderr}`);
	return result.stdout.trim();
}

function worldFromEnv(TMUX: string, TMUX_PANE: string): TmuxWorld {
	return { socket: TMUX.split(",")[0]!, TMUX, TMUX_PANE };
}

// `#{window_name}` and `#{pane_title}` of the pane the world's TMUX_PANE names.
function paneLabel(world: TmuxWorld): string {
	return tmuxAt(world.socket, ["display-message", "-p", "-t", world.TMUX_PANE, "#{window_name}\t#{pane_title}"]);
}

function startScratchServer(env: NodeJS.ProcessEnv = process.env): TmuxWorld {
	const name = `pi-agents-tmux-control-${process.pid}`;
	const started = spawnSync("tmux", ["-L", name, "-f", "/dev/null", "new-session", "-d", "-s", "launching", "sh", "-c", `while kill -0 ${process.pid} 2>/dev/null; do sleep 5; done`], { encoding: "utf8", env });
	assert.equal(started.status, 0, `scratch tmux server: ${started.stderr}`);
	const identity = spawnSync("tmux", ["-u", "-L", name, "display-message", "-p", "#{socket_path},#{pid},#{session_id}\t#{pane_id}"], { encoding: "utf8", env });
	const [TMUX, TMUX_PANE] = identity.stdout?.trim().split("\t") ?? [];
	if (identity.status !== 0 || !TMUX || !TMUX_PANE) {
		spawnSync("tmux", ["-L", name, "kill-server"], { stdio: "ignore", env });
		assert.fail("scratch tmux identity did not return both TMUX and TMUX_PANE");
	}
	return worldFromEnv(TMUX.replace(",$", ","), TMUX_PANE);
}

const launchCases = ["started", "split failed", "launcher killed", "incomplete handover", "missing handover"] as const;

test.each(launchCases)("new pane environment: %s", async (scenario) => {
	const root = tempRuntime();
	const entry = join(root, "pi");
	const agent = { ...testAgent(), pane: true };
	const stateDir = join(root, "lane's workflow state;");
	const synthetic = "pane-env-synthetic 'quoted value'\nsecond line;";
	const containsTestValue = (text: string) => text.includes("pane-env-synthetic") || text.includes("workflow state");
	writeFileSync(entry, `#!/bin/sh
set -eu
printf '%s\\0' "\${ORCH_STATE_DIR-}" "\${KENDEX_PANE_ENV_TEST-}" "$TMUX_PANE" "\${PI_SUBAGENT_ENV_TEST-}" "\${PI_BRIDGE_ENV_TEST-}" > pane-env
if ( : <&3 ) 2>/dev/null; then exit 1; fi
printf '%s\\0' "$@" > pane-argv
${scenario === "started" ? "tmux wait-for -S lane-env-ready\nexec sleep 60" : "exit 0"}
`, { mode: 0o700 });
	// Give the launcher an immediate bridge discovery result without querying an installed bridge.
	const bridge = join(root, "pi-bridge");
	writeFileSync(bridge, '#!/bin/sh\ncat "${0%/*}/bridge.json"\n', { mode: 0o700 });
	writeFileSync(join(root, "bridge.json"), JSON.stringify([{ sessionFile: paneSessionPath(root, agent.name), socketPath: join(root, "bridge.sock") }]));
	const world = startScratchServer({
		PATH: process.env.PATH,
		HOME: root,
		XDG_CONFIG_HOME: join(root, "config"),
		XDG_DATA_HOME: join(root, "data"),
		XDG_STATE_HOME: join(root, "state"),
		XDG_CACHE_HOME: join(root, "cache"),
	});
	const bootstrap = join(root, "bash-env");
	writeFileSync(bootstrap, scenario === "launcher killed" ? 'kill -KILL "$$"\n' : "set -xv\n");
	const env = {
		TMUX: world.TMUX, TMUX_PANE: world.TMUX_PANE, ORCH_STATE_DIR: stateDir,
		PI_CODING_AGENT_DIR: root,
		KENDEX_PANE_ENV_TEST: synthetic, PI_SUBAGENT_ENV_TEST: "parent", PI_BRIDGE_ENV_TEST: "parent",
		[PI_SUBAGENT_ENTRY_ENV]: entry, [PI_SUBAGENT_DEPTH_ENV]: "0", PI_BRIDGE_BIN: bridge,
		BASHOPTS: "parent shell options",
	};
	const previous = Object.fromEntries([...Object.keys(env), "BASH_ENV"].map((key) => [key, process.env[key]]));
	try {
		tmuxAt(world.socket, ["set-environment", "-t", "launching", "ORCH_STATE_DIR", "session-state"]);
		tmuxAt(world.socket, ["set-environment", "-t", "launching", "BASH_ENV", bootstrap]);
		tmuxAt(world.socket, ["set-option", "-w", "-t", "launching", "remain-on-exit", "on"]);
		tmuxAt(world.socket, ["set-hook", "-t", "launching", "pane-died", "wait-for -S lane-env-dead"]);
		const sessionEnv = () => tmuxAt(world.socket, ["show-environment", "-t", "launching"]);
		const before = sessionEnv();
		const hasSyntheticVariable = (text: string) => /^KENDEX_PANE_ENV_TEST=/m.test(text);
		assert.equal(hasSyntheticVariable(before), false, "the copy probe must be absent from the initial tmux session");
		assert.equal(hasSyntheticVariable(tmuxAt(world.socket, ["show-environment", "-g"])), false, "the copy probe must be absent from the initial tmux server");
		let handover = "";
		let splitCode: number | null = null;
		setPaneExecCaptureForTests(async (command, args, options) => {
			assert.equal(args.some(containsTestValue), false);
			const split = command === "tmux" && args[0] === "split-window";
			if (split) {
				const pathArg = args.find((arg) => arg.startsWith("PI_SUBAGENT_PANE_ENV_FILE="));
				assert.ok(pathArg);
				handover = pathArg.slice(pathArg.indexOf("=") + 1);
				assert.equal(statSync(handover).mode & 0o777, 0o600);
				if (scenario === "split failed") {
					args = [...args];
					args[args.indexOf("-t") + 1] = "%10000";
				}
				if (scenario === "incomplete handover") writeFileSync(handover, "KENDEX_PANE_ENV_TEST=incomplete\0");
				if (scenario === "missing handover") rmSync(handover);
			}
			const result = spawnSync(command, args, { cwd: options?.cwd, env: options?.env ?? process.env, input: options?.input, encoding: "utf8", timeout: 3000 });
			if (split) splitCode = result.status;
			return { code: result.status ?? 1, stdout: result.stdout, stderr: result.stderr, error: result.error };
		});
		Object.assign(process.env, env);
		delete process.env.BASH_ENV;
		clearPackageConfigCache();
		const launched = ensurePersistentPane(root, "parent", root, agent, undefined, undefined);
		if (scenario === "split failed") {
			await assert.rejects(launched);
			assert.equal(splitCode, 1);
		} else {
			const pane = await launched;
			const expected = scenario === "started" ? "lane-env-ready" : "lane-env-dead";
			const settled = spawnSync("tmux", ["-S", world.socket, "wait-for", expected], { encoding: "utf8", timeout: 3000 });
			assert.equal(settled.status, 0, settled.stderr || String(settled.error));
			if (scenario === "started") {
				const observed = readFileSync(join(root, "pane-env"), "utf8").split("\0");
				assert.deepEqual(observed, [stateDir, synthetic, pane.paneId, "", "", ""]);
				assert.notEqual(pane.paneId, world.TMUX_PANE);
				const argv = readFileSync(join(root, "pane-argv"), "utf8");
				const script = readFileSync(pane.launcherFile, "utf8");
				const terminal = tmuxAt(world.socket, ["capture-pane", "-p", "-S", "-", "-t", pane.paneId]);
				assert.equal([argv, script, terminal].some(containsTestValue), false);
			} else {
				assert.equal(existsSync(join(root, "pane-env")), false, "Pi ran after the launcher failed");
				if (scenario === "launcher killed") {
					assert.equal(tmuxAt(world.socket, ["display-message", "-p", "-t", pane.paneId, "#{pane_dead_signal}"]), "9");
					assert.equal(existsSync(handover), true, "the launcher died before taking the file");
					const deadline = performance.now() + 6000;
					while (existsSync(handover) && performance.now() < deadline) {
						await new Promise((resolve) => setTimeout(resolve, 50));
					}
				}
			}
		}
		assert.ok(handover);
		assert.equal(existsSync(handover), false);
		assert.equal(sessionEnv() === before, true, "the split changed the tmux session environment");
	} finally {
		setPaneExecCaptureForTests();
		for (const [key, value] of Object.entries(previous)) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		clearPackageConfigCache();
		spawnSync("tmux", ["-S", world.socket, "kill-server"], { stdio: "ignore" });
		rmSync(world.socket, { force: true });
	}
}, 10_000);

function childSees(): string {
	return spawnSync("sh", ["-c", 'printf "%s|%s" "$TMUX" "$TMUX_PANE"'], { encoding: "utf8" }).stdout;
}

async function titleLanded(worlds: TmuxWorld[], title: string): Promise<void> {
	for (let i = 0; i < 60; i += 1) {
		if (worlds.some((world) => paneLabel(world).endsWith(`\t${title}`))) return;
		await new Promise((resolve) => setTimeout(resolve, 50));
	}
}

async function latestTitle(setTitle: typeof setCurrentTmuxPaneTitle): Promise<void> {
	const suite = worldFromEnv(process.env.TMUX ?? "", process.env.TMUX_PANE ?? "");
	const launching = startScratchServer();
	try {
		setTitle("control-burst-first");
		process.env.TMUX = launching.TMUX;
		process.env.TMUX_PANE = launching.TMUX_PANE;
		setTitle("control-burst-last");
		process.env.TMUX = suite.TMUX;
		process.env.TMUX_PANE = suite.TMUX_PANE;
		await titleLanded([launching], "control-burst-last");
		assert.ok(paneLabel(launching).endsWith("\tcontrol-burst-last"), "latest title must retain its launching-server target");
	} finally {
		process.env.TMUX = suite.TMUX;
		process.env.TMUX_PANE = suite.TMUX_PANE;
		spawnSync("tmux", ["-S", launching.socket, "kill-server"], { stdio: "ignore", env: process.env });
		rmSync(launching.socket, { force: true });
	}
}

test("overlapping title requests keep the latest title and its server", async () => {
	await latestTitle(setCurrentTmuxPaneTitle);
	const mutant = await importRuntimeCopy("pane.ts", "pendingTitle = { paneId, title, options:", "if (titleInFlight) return; pendingTitle = { paneId, title, options:") as typeof import("../extensions/subagent/pane.js");
	await assert.rejects(latestTitle(mutant.setCurrentTmuxPaneTitle), /latest title must retain/);
});

// label | the environment the title is set under | expect: where the title and the child's values landed
const rows: Array<[string, "suite" | "launching", string]> = [
	["the suite's environment: the title lands on the suite's own server", "suite", "suite=agent:control-suite launching=unchanged child=suite"],
	["the launching shell's environment restored: the title lands on the launching server", "launching", "suite=unchanged launching=agent:control-launching child=launching"],
];

test("a pane title set by the suite lands on its own tmux server", async () => {
	const suite = worldFromEnv(process.env.TMUX ?? "", process.env.TMUX_PANE ?? "");
	assert.ok(suite.TMUX && suite.TMUX_PANE, "the preload left no suite tmux server in the environment");
	const launching = startScratchServer();
	assert.notEqual(launching.socket, suite.socket, "the control server is the suite server");
	try {
		for (const [label, env, expect] of rows) {
			const world = env === "suite" ? suite : launching;
			process.env.TMUX = world.TMUX;
			process.env.TMUX_PANE = world.TMUX_PANE;
			const before = { suite: paneLabel(suite), launching: paneLabel(launching) };
			const title = `agent:control-${env}`;
			setCurrentTmuxPaneTitle(title);
			await titleLanded([suite, launching], title);
			const after = { suite: paneLabel(suite), launching: paneLabel(launching) };
			const landed = (key: "suite" | "launching") => (after[key] === before[key] ? "unchanged" : after[key].split("\t")[1]);
			const seen = childSees().split("|")[0]?.split(",")[0];
			const child = seen === suite.socket ? "suite" : seen === launching.socket ? "launching" : `other(${seen})`;
			assert.equal(`suite=${landed("suite")} launching=${landed("launching")} child=${child}`, expect, label);
		}
	} finally {
		process.env.TMUX = suite.TMUX;
		process.env.TMUX_PANE = suite.TMUX_PANE;
		// No assertion here: a teardown failure must not replace a row's.
		spawnSync("tmux", ["-S", launching.socket, "kill-server"], { stdio: "ignore" });
		rmSync(launching.socket, { force: true });
	}
});
