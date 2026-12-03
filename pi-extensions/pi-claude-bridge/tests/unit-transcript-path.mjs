import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { getProjectDir } from "cc-session-io";

const bundle = new URL("../bundle/transcript-path.js", import.meta.url);

test("Pi help reports the checkout capability only when it loads the bridge", (t) => {
	const temporary = mkdtempSync(join(tmpdir(), "transcript-extension-"));
	t.after(() => rmSync(temporary, { recursive: true, force: true }));
	const root = realpathSync(temporary);
	const cwd = join(root, "Work Trees");
	const agent = join(root, "agent");
	const home = join(root, "home");
	for (const path of [cwd, agent, home]) mkdirSync(path);
	const selected = fileURLToPath(new URL("..", import.meta.url));
	const pi = fileURLToPath(new URL("../node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js", import.meta.url));
	const env = {
		HOME: home, XDG_CONFIG_HOME: join(home, "config"), XDG_DATA_HOME: join(home, "data"),
		XDG_STATE_HOME: join(home, "state"), XDG_CACHE_HOME: join(home, "cache"),
		PI_CODING_AGENT_DIR: agent, PATH: process.env.PATH, NO_COLOR: "1",
		AGENT_RUNTIME_CONFINED: "1", KENDEX_PI_BRIDGE_TRANSCRIPT_GRANT: "{}",
	};
	for (const [source, expected] of [[selected, true], [{ source: selected, extensions: [] }, false]]) {
		writeFileSync(join(agent, "settings.json"), JSON.stringify({ packages: [source] }));
		const help = execFileSync(process.execPath, [pi, "--help", "--approve"], { cwd, env, encoding: "utf8", timeout: 30_000 });
		assert.equal(help.split("\n").some((line) => line.trim().split(/\s+/, 1)[0] === "--claude-transcript-grant"), expected);
	}
});

test("the shipped and embedded transcript resolver agree for physical and linked checkouts", (t) => {
	const temporary = mkdtempSync(join(tmpdir(), "transcript-resolver-"));
	t.after(() => rmSync(temporary, { recursive: true, force: true }));
	const root = realpathSync(temporary);
	const seat = join(root, "seat");
	const checkout = join(root, "Work Trees", "cafe\u0301");
	const neighbour = join(root, "Work-Trees", "café");
	mkdirSync(checkout, { recursive: true });
	mkdirSync(neighbour, { recursive: true });
	const alias = join(root, "Checkout Link");
	symlinkSync(join(root, "Work Trees"), alias, "dir");
	assert.equal(getProjectDir(checkout, seat), getProjectDir(neighbour, seat));
	const source = readFileSync(bundle);
	for (const base of ["skills", ".agents/skills"]) {
		const asset = new URL(`../../../${base}/agent-runtime/runtime/src/pi-claude-transcript-path.mjs`, import.meta.url);
		assert.deepEqual(readFileSync(asset), source);
	}
	for (const [physical, supplied] of [[checkout, join(alias, "cafe\u0301")], [neighbour, neighbour]]) {
		const key = createHash("sha256").update(physical).digest("hex");
		const expected = join(seat, "projects", key);
		const args = [supplied, seat, key];
		const run = (words, options = {}) => JSON.parse(execFileSync(process.execPath, words, { env: {}, ...options }));
		assert.equal(run([fileURLToPath(bundle), ...args]), expected);
		assert.equal(run(["--input-type=module", "-", ...args], { input: source }), expected);
	}
});
