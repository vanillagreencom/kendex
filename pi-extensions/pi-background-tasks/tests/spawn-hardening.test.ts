import { expect, test } from "bun:test";
import { runSpawnFixture, SPAWN_FIXTURE_TIMEOUT_MS } from "./fixtures/spawn-child-runner.js";

const command = "fixture command";
const rows = [
	{ name: "POSIX spawn requests a detached process group", platform: "linux", detached: true, argv: ["-c", command] },
	{ name: "older Pi on Windows passes the command in argv", platform: "win32", detached: false, argv: ["-c", command] },
	{ name: "Pi 1.8 Git Bash receives the command only in its environment", platform: "win32", detached: false, shellEnvironmentTransport: true, argv: ["-c", "fixture runner"] },
];

test("registered extension spawn hardening rows", () => {
	expect.assertions(rows.length + 1);
	expect(rows.length, "spawn hardening table must contain cases").toBeGreaterThan(0);
	for (const row of rows) {
		const result = runSpawnFixture("spawn-extension.ts", { mode: "spawn", platform: row.platform, shellEnvironmentTransport: row.shellEnvironmentTransport }) as Record<string, unknown>;
		expect({ spawn: result.spawn, shellCommand: result.shellCommand, before: result.before, final: result.final, signals: result.signals, childSignals: result.childSignals, unexpected: result.unexpected, remainingTimers: result.remainingTimers }, row.name).toStrictEqual({
			spawn: { file: "fixture-shell", args: row.argv, detached: row.detached, stdio: ["ignore", "pipe", "pipe"], cwdIsPrivate: true, piRootIsPrivate: true, resultAction: "spawn", resultId: "bg-1", resultPid: 4242 },
			shellCommand: row.shellEnvironmentTransport ? command : null,
			before: { id: "bg-1", pid: 4242, status: "running", reason: null, exitCode: null, exitNotified: false },
			final: { id: "bg-1", pid: 4242, status: "completed", reason: "self-exit", exitCode: 0, exitNotified: false },
			signals: [], childSignals: [], unexpected: [], remainingTimers: [],
		});
	}
}, SPAWN_FIXTURE_TIMEOUT_MS * (rows.length + 1));
