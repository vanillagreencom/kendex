import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { getProjectDir } from "cc-session-io";
import { SessionManager } from "@earendil-works/pi-coding-agent";

const bundle = new URL("../bundle/transcript-path.js", import.meta.url);
const packageRoot = fileURLToPath(new URL("..", import.meta.url));
const pi = fileURLToPath(new URL("../node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js", import.meta.url));

test("Pi help reports the checkout capability only when it loads the bridge", (t) => {
	const temporary = mkdtempSync(join(tmpdir(), "transcript-extension-"));
	t.after(() => rmSync(temporary, { recursive: true, force: true }));
	const root = realpathSync(temporary);
	const cwd = join(root, "Work Trees");
	const agent = join(root, "agent");
	const home = join(root, "home");
	for (const path of [cwd, agent, home]) mkdirSync(path);
	const env = {
		HOME: home, XDG_CONFIG_HOME: join(home, "config"), XDG_DATA_HOME: join(home, "data"),
		XDG_STATE_HOME: join(home, "state"), XDG_CACHE_HOME: join(home, "cache"),
		PI_CODING_AGENT_DIR: agent, PATH: process.env.PATH, NO_COLOR: "1",
		AGENT_RUNTIME_CONFINED: "1", KENDEX_PI_BRIDGE_TRANSCRIPT_GRANT: "{}",
	};
	for (const [source, expected] of [[packageRoot, true], [{ source: packageRoot, extensions: [] }, false]]) {
		writeFileSync(join(agent, "settings.json"), JSON.stringify({ packages: [source] }));
		const help = execFileSync(process.execPath, [pi, "--help", "--approve"], { cwd, env, encoding: "utf8", timeout: 30_000 });
		assert.equal(help.split("\n").some((line) => line.trim().split(/\s+/, 1)[0] === "--claude-transcript-grant"), expected);
	}
});

test("Pi get_state reports the configured provider for a fresh launch and the saved provider for a resume", async (t) => {
	const root = mkdtempSync(join(tmpdir(), "transcript-model-"));
	t.after(() => rmSync(root, { recursive: true, force: true }));
	const cwd = join(root, "checkout");
	const agent = join(root, "agent");
	const home = join(root, "home");
	for (const path of [cwd, agent, home]) mkdirSync(path);
	const env = {
		HOME: home, PI_CODING_AGENT_DIR: agent, PATH: process.env.PATH, NO_COLOR: "1",
		ANTHROPIC_API_KEY: "test-key", CLAUDE_CODE_OAUTH_TOKEN: "test-token",
	};
	const settings = join(agent, "settings.json");
	async function readModel(...args) {
		const child = spawn(process.execPath, [pi, "--mode", "rpc", "--approve", ...args], { cwd, env, timeout: 20_000 });
		const exit = once(child, "close");
		let stderr = "";
		child.stderr.setEncoding("utf8").on("data", (text) => { stderr += text; });
		const lines = createInterface({ input: child.stdout });
		child.stdin.write('{"id":"kendex-start-model","type":"get_state"}\n');
		let result;
		for await (const line of lines) {
			if (!line.startsWith("{")) continue;
			const message = JSON.parse(line);
			if (message.id !== "kendex-start-model" || message.command !== "get_state") continue;
			result = message;
			break;
		}
		child.stdin.end();
		assert.equal((await exit)[0], 0, stderr);
		assert.equal(result?.success, true, stderr);
		return result.data.model.provider;
	}
	writeFileSync(settings, JSON.stringify({ packages: [packageRoot], defaultProvider: "pi-claude", defaultModel: "claude-haiku-4-5" }));
	assert.equal(await readModel("--no-session"), "pi-claude");
	const session = SessionManager.create(cwd, join(agent, "sessions"));
	session.appendModelChange("pi-claude", "claude-haiku-4-5");
	session.appendMessage({ role: "user", content: "prior turn", timestamp: Date.now() });
	writeFileSync(settings, JSON.stringify({ packages: [packageRoot], defaultProvider: "anthropic", defaultModel: "claude-haiku-4-5" }));
	assert.equal(await readModel("--no-session"), "anthropic");
	assert.equal(await readModel("--session", session.getSessionFile()), "pi-claude");
	env.OPENAI_API_KEY = "test-key";
	delete env.ANTHROPIC_API_KEY;
	writeFileSync(settings, JSON.stringify({ packages: [packageRoot], defaultProvider: "openai", defaultModel: "gpt-5.4" }));
	assert.equal(await readModel("--no-session"), "openai");
	assert.equal(await readModel("--no-session", "--model", "fable"), "pi-claude");
	assert.equal(await readModel("--no-session", "--model", "pi-claude/claude-haiku-4-5"), "pi-claude");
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
