// The suite's tmux world, set up in tests/preload.ts: a pane title set
// through the real code path lands on the server this run started, never on
// another test-owned server, and a child spawned with the default
// environment carries the same values this process holds. A scratch server
// plays the launching shell's server so both rows use stable panes owned by
// this test.
import { test } from "bun:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ensurePersistentPane, PI_SUBAGENT_DEPTH_ENV, PI_SUBAGENT_ENTRY_ENV, setCurrentTmuxPaneTitle } from "../extensions/subagent/pane.js";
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

function startScratchServer(): TmuxWorld {
	const name = `pi-agents-tmux-control-${process.pid}`;
	const started = spawnSync("tmux", ["-L", name, "-f", "/dev/null", "new-session", "-d", "-s", "launching", "sh", "-c", `while kill -0 ${process.pid} 2>/dev/null; do sleep 5; done`], { encoding: "utf8" });
	assert.equal(started.status, 0, `scratch tmux server: ${started.stderr}`);
	const [TMUX, TMUX_PANE] = spawnSync("tmux", ["-L", name, "display-message", "-p", "#{socket_path},#{pid},#{session_id}\t#{pane_id}"], { encoding: "utf8" }).stdout.trim().split("\t");
	return worldFromEnv(TMUX!.replace(",$", ","), TMUX_PANE!);
}

test("a new agent pane gets the lane's ORCH_STATE_DIR without changing the tmux session", async () => {
	const root = tempRuntime();
	const entry = join(root, "pi");
	const agent = { ...testAgent(), pane: true };
	const stateDir = join(root, "lane's workflow state;");
	writeFileSync(entry, `#!/bin/sh
set -eu
printf '%s' "\${ORCH_STATE_DIR-}" > pane-state-dir
tmux wait-for -S lane-env-ready
exec sleep 60
`, { mode: 0o700 });
	// Give the launcher an immediate bridge discovery result without querying an installed bridge.
	const bridge = join(root, "pi-bridge");
	writeFileSync(bridge, '#!/bin/sh\ncat "${0%/*}/bridge.json"\n', { mode: 0o700 });
	writeFileSync(join(root, "bridge.json"), JSON.stringify([{ sessionFile: paneSessionPath(root, agent.name), socketPath: join(root, "bridge.sock") }]));
	const world = startScratchServer();
	const env = {
		TMUX: world.TMUX, TMUX_PANE: world.TMUX_PANE, ORCH_STATE_DIR: stateDir,
		[PI_SUBAGENT_ENTRY_ENV]: entry, [PI_SUBAGENT_DEPTH_ENV]: "0", PI_BRIDGE_BIN: bridge,
	};
	const previous = Object.fromEntries(Object.keys(env).map((key) => [key, process.env[key]]));
	try {
		tmuxAt(world.socket, ["set-environment", "-t", "launching", "ORCH_STATE_DIR", "session-state"]);
		Object.assign(process.env, env);
		await ensurePersistentPane(root, "parent", root, agent, undefined, undefined);
		const ready = spawnSync("tmux", ["-S", world.socket, "wait-for", "lane-env-ready"], { encoding: "utf8", timeout: 3000 });
		assert.equal(ready.status, 0, ready.stderr || String(ready.error));
		assert.equal(readFileSync(join(root, "pane-state-dir"), "utf8"), stateDir);
		assert.equal(tmuxAt(world.socket, ["show-environment", "-t", "launching", "ORCH_STATE_DIR"]), "ORCH_STATE_DIR=session-state");
	} finally {
		for (const [key, value] of Object.entries(previous)) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		spawnSync("tmux", ["-S", world.socket, "kill-server"], { stdio: "ignore" });
		rmSync(world.socket, { force: true });
	}
});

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
