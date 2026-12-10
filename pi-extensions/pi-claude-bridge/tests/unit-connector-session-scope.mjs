import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createSession, openSession } from "cc-session-io";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { InMemoryTransport } from "@modelcontextprotocol/sdk/inMemory.js";
import claudeBridge, {
	__testSetSdkQueryFactory,
	onPiHistoryReplaced,
	primeConnectorServers,
	setSessionConnectorScope,
	streamClaudeAgentSdk,
} from "../src/index.ts";
import { connectorCachePath, readCachedConnectors, writeCachedConnectors } from "../src/connector-cache.ts";
import { clearPackageConfigCache } from "../src/package-config.ts";
import { ctx, deleteQueryLane } from "../src/query-state.ts";
import { deleteSharedSessionLane, setExtensionApi, setSharedSession } from "../src/bridge-state.ts";
import { deleteBillingIdentityLane } from "../src/billing-identity.ts";
import { runInRequestLane } from "../src/request-lane.ts";
import { answerSdkQuery, heldSdkQuery } from "./lib/fake-sdk-query.mjs";
import { piContext } from "./lib/transcript.mjs";
import { waitFor } from "./lib/wait-for.mjs";

const model = {
	id: "claude-haiku-4-5", api: "claude-bridge", provider: "pi-claude",
	cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
};
const tool = { name: "echo", description: "Return the supplied value", parameters: { type: "object", properties: { value: { type: "string" } } } };
const user = (content) => ({ role: "user", content, timestamp: Date.now() });
const calendar = { name: "Google Calendar", installState: "connected", installedServerId: "fixture-calendar" };
const gmail = { name: "Gmail", installState: "connected", installedServerId: "fixture-gmail" };
const calendarServer = "claude.ai Google Calendar";
const gmailServer = "claude.ai Gmail";

function fixture(t, inventory, live = () => inventory ? Response.json({ results: inventory }) : new Response(null, { status: 503 })) {
	const root = mkdtempSync(join(tmpdir(), "bridge-connector-scope-"));
	const env = {
		CLAUDE_CONFIG_DIR: root,
		PI_CODING_AGENT_DIR: root,
		CLAUDE_BRIDGE_ISOLATED: "1",
		CLAUDE_BRIDGE_ENABLE_CONNECTORS: "1",
		CLAUDE_BRIDGE_CONNECTOR_DECLARE: "on",
		CLAUDE_BRIDGE_CONNECTOR_WRITE: undefined,
		CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: undefined,
	};
	const previous = Object.fromEntries(Object.keys(env).map((key) => [key, process.env[key]]));
	const setEnv = (values) => {
		for (const [key, value] of Object.entries(values)) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
	};
	const sessions = new Set();
	t.after(() => {
		for (const id of sessions) {
			setSessionConnectorScope(id, "account-default");
			deleteBillingIdentityLane(id);
			deleteSharedSessionLane(id);
			deleteQueryLane(id);
		}
		__testSetSdkQueryFactory();
		setEnv(previous);
		clearPackageConfigCache();
		rmSync(root, { recursive: true, force: true });
	});
	setEnv(env);
	clearPackageConfigCache();
	writeFileSync(join(root, "claude-bridge.json"), JSON.stringify({
		provider: { appendSystemPrompt: false, strictMcpConfig: false, fastMode: true, settingSources: ["user"] },
	}));
	writeFileSync(join(root, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "offline-fixture" } }));
	writeFileSync(join(root, ".claude.json"), JSON.stringify({ oauthAccount: { organizationUuid: "fixture-org" } }));
	const fetch = t.mock.method(globalThis, "fetch", live);
	if (inventory) assert.equal(writeCachedConnectors(inventory, root), true);
	const queries = [];
	__testSetSdkQueryFactory(({ options }) => {
		queries.push(options);
		return answerSdkQuery("fixture reply", options.resume ?? randomUUID());
	});
	const start = (id, messages = [user("fixture prompt")], options = {}) => {
		sessions.add(id);
		const tools = options.cacheRetention === "none" ? undefined : [tool];
		return streamClaudeAgentSdk(model, piContext({ messages, tools }), { sessionId: id, cwd: root, ...options });
	};
	return { root, queries, start, fetch, setEnv, async turn(id, messages, options) {
		const result = await terminal(start(id, messages, options));
		assert.equal(await waitFor(() => runInRequestLane(id, () => ctx().activeQuery === null)), true);
		return result;
	} };
}

async function terminal(stream) {
	let last;
	for await (const event of stream) last = event;
	return last;
}

function assertRequiredRefusal(result) {
	assert.deepEqual(
		{ type: result?.type, reason: result?.error?.rawStopReason },
		{ type: "error", reason: "required_connector_unavailable" },
	);
}

async function bridgedTools(server) {
	const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
	const client = new Client({ name: "fixture", version: "1" });
	try {
		assert.equal(server.type, "sdk");
		await server.instance.connect(serverTransport);
		await client.connect(clientTransport);
		return (await client.listTools()).tools.map(({ name }) => name);
	} finally {
		await client.close();
	}
}

test("session connector scopes reach the SDK and survive a Pi history rebuild", async (t) => {
	const { root, queries, turn } = fixture(t, [gmail, calendar]);
	const rows = [
		{ id: "ordinary", scope: "account-default", cloud: [gmailServer, calendarServer], discovery: "1", strict: undefined },
		{ id: "no-connectors", scope: "none", cloud: [], discovery: "0", strict: true },
		{ id: "calendar-only", scope: "required-google-calendar", cloud: [calendarServer], discovery: "0", strict: true },
		{ id: "calendar-only", rebuild: true, cloud: [calendarServer], discovery: "0", strict: true },
		{ id: "separate-session", cloud: [gmailServer, calendarServer], discovery: "1", strict: undefined },
	];
	for (const row of rows) {
		if (row.scope) setSessionConnectorScope(row.id, row.scope);
		if (row.rebuild) runInRequestLane(row.id, () => onPiHistoryReplaced("session_compact"));
		const result = await turn(row.id, row.rebuild ? [
			user("replacement history"),
			{ role: "assistant", content: [{ type: "text", text: "prior reply" }], timestamp: Date.now() },
			user("next prompt"),
		] : undefined);
		assert.equal(result?.type, "done", row.id);
		const options = queries.at(-1);
		const { "custom-tools": piServer, ...cloud } = options.mcpServers;
		assert.deepEqual(Object.keys(cloud), row.cloud, row.id);
		if (cloud[calendarServer]) assert.deepEqual(cloud[calendarServer], {
			type: "claudeai-proxy", id: "fixture-calendar",
			url: "https://mcp-proxy.anthropic.com/v1/mcp/fixture-calendar", alwaysLoad: true,
		});
		assert.deepEqual(await bridgedTools(piServer), ["echo"], row.id);
		assert.equal(options.strictMcpConfig, row.strict, row.id);
		assert.equal(options.env.ENABLE_CLAUDEAI_MCP_SERVERS, row.discovery, row.id);
		assert.deepEqual(options.settings, row.strict
			? { env: { ENABLE_CLAUDEAI_MCP_SERVERS: "0" }, fastMode: true }
			: { fastMode: true }, row.id);
		assert.deepEqual(options.settingSources, ["user"], row.id);
		if (row.rebuild) {
			const imported = openSession({ sessionId: options.resume, projectPath: root, claudeDir: root });
			assert.match(readFileSync(imported.jsonlPath, "utf8"), /replacement history/);
		}
		if (row.scope === "required-google-calendar") {
			const name = "mcp__claude_ai_Google_Calendar__create_event";
			assert.ok(options.disallowedTools.includes(name));
			const outcomes = await Promise.all(options.hooks.PreToolUse.flatMap(({ hooks }) => hooks.map((hook) =>
				hook({ hook_event_name: "PreToolUse", tool_name: name, tool_input: {}, tool_use_id: "fixture" },
					"fixture", { signal: new AbortController().signal }))));
			assert.ok(outcomes.some(({ hookSpecificOutput }) => hookSpecificOutput?.permissionDecision === "deny"));
		}
	}
});

test("required Calendar fails before the SDK when its declaration is unavailable", async (t) => {
	for (const [label, inventory] of [
		["no inventory", undefined],
		["no connected Calendar", [gmail, { ...calendar, installState: "disconnected" }]],
		["no usable Calendar ID", [gmail, { ...calendar, installedServerId: " " }]],
	]) {
		await t.test(label, async (t) => {
			const { queries, turn } = fixture(t, inventory);
			const id = "calendar-required";
			setSessionConnectorScope(id, "required-google-calendar");
			const result = await turn(id);
			assertRequiredRefusal(result);
			assert.deepEqual(queries, []);
		});
	}
});

test("Pi one-shot summaries use no account connectors and leave the live scope alone", async (t) => {
	const { queries, turn } = fixture(t, [gmail, calendar]);
	const id = "live";
	setSessionConnectorScope(id, "required-google-calendar");
	// Pi's completeSummarization reuses the live id for /bug and can mint a
	// fresh id for compaction or a branch summary.
	for (const summaryId of [id, "branch-summary"]) {
		assert.equal((await turn(summaryId, [user("summarize")], { cacheRetention: "none" }))?.type, "done");
		const options = queries.at(-1);
		assert.deepEqual(Object.keys(options.mcpServers ?? {}), [], summaryId);
		assert.equal(options.env.ENABLE_CLAUDEAI_MCP_SERVERS, "0", summaryId);
		assert.equal(options.strictMcpConfig, true, summaryId);
	}
	assert.equal((await turn(id))?.type, "done");
	assert.deepEqual(Object.keys(queries.at(-1).mcpServers).filter((name) => name !== "custom-tools"), [calendarServer]);
});

test("a deferred steer starts with the current Pi connector scope", { timeout: 5000 }, async (t) => {
	const { start, queries } = fixture(t, [gmail, calendar]);
	const id = "steering";
	const sessionId = randomUUID();
	const toolCall = { type: "toolCall", id: "queued-call", name: "echo", arguments: { value: "input" } };
	const held = heldSdkQuery([
		{ type: "system", subtype: "init", session_id: sessionId },
		{ type: "assistant", message: { content: [{ type: "tool_use", id: toolCall.id, name: "mcp__custom-tools__echo", input: toolCall.arguments }] } },
	]);
	t.after(() => held.release());
	__testSetSdkQueryFactory(({ options }) => {
		queries.push(options);
		return queries.length === 1 ? held.query : answerSdkQuery("replayed steer", sessionId);
	});
	const first = user("start query");
	const opening = terminal(start(id, [first]));
	await held.record.entered;
	assert.equal((await opening)?.reason, "toolUse");
	assert.equal(queries[0].env.ENABLE_CLAUDEAI_MCP_SERVERS, "1");
	assert.ok(queries[0].mcpServers[calendarServer]);
	setSessionConnectorScope(id, "none");
	const replay = terminal(start(id, [
		first,
		{ role: "assistant", content: [toolCall], timestamp: Date.now() },
		{ role: "toolResult", toolCallId: toolCall.id, toolName: toolCall.name, content: [{ type: "text", text: "output" }], isError: false, timestamp: Date.now() },
		user("queued steer"),
	]));
	held.release([{ type: "result", subtype: "success", result: "initial done" }]);
	assert.equal((await replay)?.type, "done");
	assert.equal(queries.length, 2);
	assert.equal(queries[1].resume, sessionId);
	assert.deepEqual(Object.keys(queries[1].mcpServers), ["custom-tools"]);
	assert.equal(queries[1].mcpServers["custom-tools"], queries[0].mcpServers["custom-tools"]);
	assert.equal(queries[1].env.ENABLE_CLAUDEAI_MCP_SERVERS, "0");
	assert.equal(queries[1].strictMcpConfig, true);
	assert.equal(queries[1].hooks, undefined);
});

test("only a completed empty inventory replaces a disk snapshot", async (t) => {
	for (const [label, live] of [
		["completed empty", () => Response.json({ results: [] })],
		["fetch failed", () => new Response(null, { status: 503 })],
	]) {
		await t.test(label, async (t) => {
			const { root, queries, turn } = fixture(t, [calendar], live);
			const path = connectorCachePath(root);
			const previous = readFileSync(path);
			const id = "stale-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			assertRequiredRefusal(await turn(id));
			assert.deepEqual(queries, []);
			if (label === "completed empty") {
				assert.deepEqual(JSON.parse(readFileSync(path, "utf8")).connectors, []);
				assert.equal(readCachedConnectors(root), undefined);
			} else {
				assert.deepEqual(readFileSync(path), previous);
			}
		});
	}
});

test("required Calendar joins the cold prime and refreshes a negative live inventory on retry", { timeout: 5000 }, async (t) => {
	for (const [label, coldCalendar] of [["connected on the first turn", true], ["connected after a refusal", false]]) {
		await t.test(label, async (t) => {
			const entered = Promise.withResolvers();
			const inventory = Promise.withResolvers();
			let live = inventory.promise;
			const { root, queries, fetch, start, turn } = fixture(t, undefined, () => {
				entered.resolve();
				return live;
			});
			t.after(() => inventory.resolve(Response.json({ results: [] })));
			primeConnectorServers(root);
			await entered.promise;
			const id = "cold-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			const first = terminal(start(id));
			assert.deepEqual(queries, []);
			inventory.resolve(Response.json({ results: coldCalendar ? [gmail, calendar] : [gmail] }));
			const result = await first;
			assert.equal(fetch.mock.callCount(), 1, "the required query joined the pending prime");
			if (coldCalendar) {
				assert.equal(result?.type, "done");
			} else {
				assertRequiredRefusal(result);
				live = Promise.resolve(Response.json({ results: [gmail, calendar] }));
				assert.equal((await turn(id))?.type, "done");
				assert.equal(fetch.mock.callCount(), 2, "the retry refreshed the negative inventory");
			}
			assert.deepEqual(Object.keys(queries.at(-1).mcpServers).filter((name) => name !== "custom-tools"), [calendarServer]);
		});
	}
});

test("an aborted Calendar lookup does not start a late SDK child", { timeout: 5000 }, async (t) => {
	const entered = Promise.withResolvers();
	const inventory = Promise.withResolvers();
	const { root, queries, start } = fixture(t, undefined, () => {
		entered.resolve();
		return inventory.promise;
	});
	t.after(() => inventory.resolve(Response.json({ results: [] })));
	const id = "aborted-calendar";
	const controller = new AbortController();
	setSessionConnectorScope(id, "required-google-calendar");
	const stream = terminal(start(id, undefined, { signal: controller.signal }));
	await entered.promise;
	controller.abort();
	assert.equal((await stream)?.reason, "aborted");
	inventory.resolve(Response.json({ results: [calendar] }));
	assert.equal(await waitFor(() => readCachedConnectors(root)?.at(0)?.name === calendar.name), true);
	assert.deepEqual(queries, []);
});

test("required Calendar refuses a disabled connector route before fetching or spawning", async (t) => {
	for (const setting of ["CLAUDE_BRIDGE_ENABLE_CONNECTORS", "CLAUDE_BRIDGE_CONNECTOR_DECLARE"]) {
		await t.test(setting, async (t) => {
			const { setEnv, queries, fetch, turn } = fixture(t, [calendar]);
			setEnv({ [setting]: "off" });
			setSessionConnectorScope(setting, "required-google-calendar");
			assertRequiredRefusal(await turn(setting));
			assert.equal(fetch.mock.callCount(), 0);
			assert.deepEqual(queries, []);
		});
	}
});

test("required Calendar refusal leaves an existing transcript byte for byte", async (t) => {
	const { root, queries, turn } = fixture(t, []);
	const id = "guarded-transcript";
	const transcript = createSession({ sessionId: randomUUID(), projectPath: root, claudeDir: root });
	transcript.importMessages([{ role: "user", content: "previous conversation" }]);
	transcript.save();
	const original = readFileSync(transcript.jsonlPath);
	runInRequestLane(id, () => {
		setSharedSession({ sessionId: transcript.sessionId, cwd: root, cursor: 2 });
		onPiHistoryReplaced("session_compact");
	});
	setSessionConnectorScope(id, "required-google-calendar");
	assertRequiredRefusal(await turn(id, [
		user("replacement history"),
		{ role: "assistant", content: [{ type: "text", text: "prior reply" }], timestamp: Date.now() },
		user("next prompt"),
	]));
	assert.deepEqual(queries, []);
	assert.deepEqual(readFileSync(transcript.jsonlPath), original);
});

test("Pi session shutdown clears the departing session's connector scope", async (t) => {
	const { root, queries, turn } = fixture(t, [gmail, calendar]);
	const handlers = new Map();
	claudeBridge({
		on: (event, handler) => handlers.set(event, [...(handlers.get(event) ?? []), handler]),
		events: { on: () => () => {}, emit() {} },
		registerProvider() {}, registerCommand() {},
	});
	t.after(() => setExtensionApi(undefined));
	const id = "departing-session";
	const ctx = {
		sessionManager: { getSessionId: () => id, getEntries: () => [], getCwd: () => root },
		ui: { notify() {} },
		cwd: root,
	};
	setSessionConnectorScope(id, "none");
	for (const handler of handlers.get("session_start")) await handler({ reason: "new" }, ctx);
	for (const handler of handlers.get("session_shutdown")) await handler({ reason: "quit" }, ctx);
	assert.equal((await turn(id))?.type, "done");
	assert.equal(queries.at(-1).env.ENABLE_CLAUDEAI_MCP_SERVERS, "1");
});
