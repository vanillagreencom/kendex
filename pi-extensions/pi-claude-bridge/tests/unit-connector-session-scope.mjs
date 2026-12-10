import "./lib/debug-env.mjs";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { createSession, getSessionPath, openSession } from "cc-session-io";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { InMemoryTransport } from "@modelcontextprotocol/sdk/inMemory.js";
import claudeBridge, {
	__testSetSdkQueryFactory,
	connectorServersSnapshot,
	onPiHistoryReplaced,
	primeConnectorServers,
	setSessionConnectorScope,
	streamClaudeAgentSdk,
} from "../src/index.ts";
import { connectorCachePath, readCachedConnectors, writeCachedConnectors } from "../src/connector-cache.ts";
import { DEBUG_LOG_PATH } from "../src/debug.ts";
import { clearPackageConfigCache } from "../src/package-config.ts";
import { __testQueryLaneCount, ctx, deleteQueryLane } from "../src/query-state.ts";
import { deleteSharedSessionLane, getSharedSession, setExtensionApi, setSharedSession } from "../src/bridge-state.ts";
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

function answerWithConnectorStatus(text, sessionId, status) {
	const query = answerSdkQuery(text, sessionId);
	return {
		...query,
		async *[Symbol.asyncIterator]() {
			for await (const message of query) {
				yield message.type === "system" ? {
					...message,
					mcp_servers: [
						{ name: gmailServer, status: "connected" },
						...(status ? [{ name: calendarServer, status }] : []),
					],
				} : message;
			}
		},
	};
}

function fixture(t, inventory, live = () => inventory ? Response.json({ results: inventory }) : new Response(null, { status: 503 })) {
	const root = mkdtempSync(join(tmpdir(), "bridge-connector-scope-"));
	const env = {
		CLAUDE_CONFIG_DIR: root,
		HOME: root,
		USERPROFILE: root,
		XDG_CONFIG_HOME: join(root, "config"),
		XDG_DATA_HOME: join(root, "data"),
		XDG_STATE_HOME: join(root, "state"),
		XDG_CACHE_HOME: join(root, "cache"),
		PI_CODING_AGENT_DIR: root,
		CLAUDE_CODE_OAUTH_TOKEN: undefined,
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
	const setProvider = (settings) => {
		writeFileSync(join(root, "claude-bridge.json"), JSON.stringify({
			provider: { appendSystemPrompt: false, strictMcpConfig: false, fastMode: true, ...settings },
		}));
		clearPackageConfigCache();
	};
	setProvider();
	writeFileSync(join(root, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "offline-fixture" } }));
	writeFileSync(join(root, ".claude.json"), JSON.stringify({ oauthAccount: { organizationUuid: "fixture-org" } }));
	const fetch = t.mock.method(globalThis, "fetch", live);
	if (inventory) assert.equal(writeCachedConnectors(inventory, root), true);
	const queries = [];
	__testSetSdkQueryFactory(({ options }) => {
		queries.push(options);
		return answerWithConnectorStatus("fixture reply", options.resume ?? randomUUID(), options.mcpServers?.[calendarServer] ? "connected" : undefined);
	});
	const start = (id, messages = [user("fixture prompt")], options = {}) => {
		sessions.add(id);
		const tools = options.cacheRetention === "none" ? undefined : [tool];
		return streamClaudeAgentSdk(model, piContext({ messages, tools }), { sessionId: id, cwd: root, ...options });
	};
	return { root, queries, start, fetch, setEnv, setProvider, async turn(id, messages, options) {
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

function assertRequiredRefusal(result, reason = "required_connector_unavailable") {
	assert.deepEqual(
		{ type: result?.type, reason: result?.error?.rawStopReason },
		{ type: "error", reason },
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

test("required Calendar renews a rejected Claude token before resolving the inventory", { timeout: 5000 }, async (t) => {
	for (const { name, renew, status, expected, auth } of [
		{ name: "renewal joins a background inventory read", renew: true, status: 200, expected: "done" },
		{ name: "the credential owner cannot renew the token", renew: false, status: 401, expected: "error", auth: true },
		{ name: "the renewed login has no Calendar", renew: true, status: 200, expected: "error" },
		{ name: "the renewed token is also rejected", renew: true, status: 401, expected: "error", auth: true },
	]) {
		await t.test(name, async (t) => {
			const entered = Promise.withResolvers();
			const rejected = Promise.withResolvers();
			const { root, turn, fetch, setEnv } = fixture(t, [calendar], (_url, { headers }) => {
				if (headers.Authorization === "Bearer offline-fixture") {
					entered.resolve();
					return rejected.promise;
				}
				assert.equal(headers.Authorization, "Bearer renewed-fixture");
				return status === 401 ? new Response(null, { status }) : Response.json({ results: expected === "done" ? [calendar] : [gmail] });
			});
			const requests = [];
			__testSetSdkQueryFactory(({ prompt, options }) => {
				requests.push({ prompt, options });
				if (prompt === "/usage") {
					return {
						...answerSdkQuery("usage", randomUUID()),
						async *[Symbol.asyncIterator]() {
							yield { type: "result", subtype: "success" };
							if (renew) writeFileSync(join(options.env.CLAUDE_CONFIG_DIR, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "renewed-fixture" } }));
						},
					};
				}
				return answerWithConnectorStatus("fixture calendar read", randomUUID(), "connected");
			});
			t.after(() => rejected.resolve(new Response(null, { status: 401 })));
			primeConnectorServers(root);
			await entered.promise;
			const id = "expired-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			const result = turn(id);
			const other = join(root, "different-profile");
			mkdirSync(other);
			setEnv({ CLAUDE_CONFIG_DIR: other });
			rejected.resolve(new Response(null, { status: 401 }));
			const outcome = await result;
			if (expected === "done") assert.equal(outcome?.type, "done");
			else assertRequiredRefusal(outcome, auth ? "required_connector_authentication_failed" : undefined);
			assert.deepEqual(requests.map(({ prompt }) => prompt), expected === "done" ? ["/usage", "fixture prompt"] : ["/usage"]);
			assert.equal(requests[0].options.env.CLAUDE_CONFIG_DIR, root);
			assert.equal(requests[0].options.env.ENABLE_CLAUDEAI_MCP_SERVERS, "0");
			assert.equal(requests[0].options.persistSession, false);
			assert.equal(fetch.mock.callCount(), renew ? 2 : 1);
			if (expected === "done") assert.ok(requests[1].options.mcpServers[calendarServer]);
		});
	}
});

test("required Calendar fails when the SDK cannot attach the declared server", async (t) => {
	for (const status of ["needs-auth", "failed", undefined]) {
		await t.test(status ?? "missing status", async (t) => {
			const { turn } = fixture(t, [calendar]);
			const declarations = [];
			__testSetSdkQueryFactory(({ options }) => {
				declarations.push(options.mcpServers[calendarServer]);
				return answerWithConnectorStatus("[]", randomUUID(), status);
			});
			const id = "unattached-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			assertRequiredRefusal(await turn(id));
			assert.equal(declarations[0]?.id, calendar.installedServerId);
			setSessionConnectorScope(id, "account-default");
			assert.equal((await turn(id))?.type, "done");
		});
	}
});

test("required Calendar refuses an environment-only Claude login without connector credentials", async (t) => {
	const { root, queries, turn, fetch, setEnv } = fixture(t, [calendar]);
	rmSync(join(root, ".credentials.json"));
	rmSync(join(root, ".claude.json"));
	setEnv({ CLAUDE_CODE_OAUTH_TOKEN: "offline-fixture" });
	const id = "calendar-env-login";
	assert.equal((await turn(id))?.type, "done");
	setSessionConnectorScope(id, "required-google-calendar");
	const logStart = readFileSync(DEBUG_LOG_PATH).length;
	assertRequiredRefusal(await turn(id));
	const refusalKinds = Array.from(
		readFileSync(DEBUG_LOG_PATH).subarray(logStart).toString().matchAll(/\] required_connector_unavailable: (\w+)$/gm),
		([, kind]) => kind,
	);
	assert.deepEqual(refusalKinds, ["credentials"]);
	assert.equal(fetch.mock.callCount(), 0);
	assert.equal(queries.length, 1);
});

test("Pi one-shot summaries use no account connectors and leave the live scope alone", async (t) => {
	const { queries, turn } = fixture(t, [gmail, calendar]);
	const id = "live";
	setSessionConnectorScope(id, "required-google-calendar");
	assert.equal((await turn(id))?.type, "done");
	const live = structuredClone(runInRequestLane(id, getSharedSession));
	assert.ok(live?.sessionId);
	assert.ok(live.cursor > 0);
	// /bug can pass the live Pi id even though the request is marked one-shot.
	for (const summaryId of [id, "branch-summary"]) {
		assert.equal((await turn(summaryId, [user("summarize")], { cacheRetention: "none" }))?.type, "done");
		const options = queries.at(-1);
		assert.deepEqual(Object.keys(options.mcpServers ?? {}), [], summaryId);
		assert.equal(options.env.ENABLE_CLAUDEAI_MCP_SERVERS, "0", summaryId);
		assert.equal(options.strictMcpConfig, true, summaryId);
		assert.deepEqual(runInRequestLane(id, getSharedSession), live);
	}
	assert.equal((await turn(id))?.type, "done");
	assert.deepEqual(Object.keys(queries.at(-1).mcpServers).filter((name) => name !== "custom-tools"), [calendarServer]);
});

test("a one-shot preflight failure releases its query lane and preserves the error", (t) => {
	const { root, queries, start, setProvider } = fixture(t, [calendar]);
	const executable = join(root, "missing-claude");
	setProvider({ pathToClaudeCodeExecutable: executable });
	const billingLanes = globalThis[Symbol.for("kendex.pi.claude-bridge.billing-identity-lanes.v1")];
	const before = __testQueryLaneCount();
	const billingBefore = billingLanes.size;
	assert.throws(() => start("live", undefined, { cacheRetention: "none" }), {
		name: "ClaudeExecutablePreflightError", code: "ENOENT", path: executable,
	});
	assert.equal(__testQueryLaneCount(), before);
	assert.equal(billingLanes.size, billingBefore);
	assert.deepEqual(queries, []);
});

function gatedInventory(t) {
	const entered = Promise.withResolvers();
	const inventory = Promise.withResolvers();
	t.after(() => inventory.resolve(Response.json({ results: [] })));
	return {
		entered: entered.promise,
		live: () => {
			entered.resolve();
			return inventory.promise;
		},
		release: () => inventory.resolve(Response.json({ results: [gmail, calendar] })),
	};
}

test("a Calendar wait keeps the scheduled Claude transcript directory", { timeout: 5000 }, async (t) => {
	const gate = gatedInventory(t);
	const { root, queries, turn, fetch, setEnv } = fixture(t, undefined, gate.live);
	const other = join(root, "other-profile");
	mkdirSync(other);
	const primePiDir = join(root, "prime-pi");
	const snapshotPiDir = join(root, "snapshot-pi");
	setEnv({ PI_CODING_AGENT_DIR: primePiDir });
	primeConnectorServers(root);
	await gate.entered;
	setEnv({ PI_CODING_AGENT_DIR: snapshotPiDir });
	assert.deepEqual(connectorServersSnapshot(root), {});
	setEnv({ PI_CODING_AGENT_DIR: root });
	const id = "scheduled-transcript";
	setSessionConnectorScope(id, "required-google-calendar");
	const result = turn(id, [
		user("history to rebuild"),
		{ role: "assistant", content: [{ type: "text", text: "prior reply" }], timestamp: Date.now() },
		user("next prompt"),
	]);
	assert.deepEqual(queries, []);
	setEnv({ CLAUDE_CONFIG_DIR: other });
	gate.release();
	assert.equal((await result)?.type, "done");
	assert.equal(fetch.mock.callCount(), 1);
	for (const piDir of [primePiDir, snapshotPiDir, root]) {
		assert.deepEqual(readCachedConnectors(root, undefined, piDir), [gmail, calendar], piDir);
	}
	const options = queries[0];
	assert.equal(options.env.CLAUDE_CONFIG_DIR, root);
	assert.ok(options.resume);
	const imported = openSession({ sessionId: options.resume, projectPath: root, claudeDir: options.env.CLAUDE_CONFIG_DIR });
	assert.match(readFileSync(imported.jsonlPath, "utf8"), /history to rebuild/);
	assert.equal(existsSync(getSessionPath(options.resume, root, other)), false);
});

test("a Calendar wait keeps the scheduled default Pi connector cache directory", { timeout: 5000 }, async (t) => {
	const gate = gatedInventory(t);
	const { root, queries, turn, setEnv } = fixture(t, undefined, gate.live);
	const other = join(root, "other-home");
	mkdirSync(other);
	mkdirSync(join(root, ".claude"));
	writeFileSync(join(root, ".claude", ".credentials.json"), readFileSync(join(root, ".credentials.json")));
	setEnv({ CLAUDE_CONFIG_DIR: undefined, PI_CODING_AGENT_DIR: undefined });
	const scheduledPath = connectorCachePath();
	assert.equal(dirname(scheduledPath), join(root, ".pi", "agent", "connector-cache"));
	const id = "scheduled-default-cache";
	setSessionConnectorScope(id, "required-google-calendar");
	const result = turn(id);
	await gate.entered;
	assert.deepEqual(queries, []);
	setEnv({ HOME: other, USERPROFILE: other });
	const otherPath = connectorCachePath();
	assert.equal(dirname(otherPath), join(other, ".pi", "agent", "connector-cache"));
	gate.release();
	assert.equal((await result)?.type, "done");
	assert.equal(queries[0].env.HOME, root);
	assert.deepEqual(JSON.parse(readFileSync(scheduledPath, "utf8")).connectors, [gmail, calendar]);
	assert.equal(existsSync(otherPath), false);
});

test("a fresh child uses the scope and permission at launch after a live read", { timeout: 5000 }, async (t) => {
	for (const [label, change, spawns] of [
		["connector environment disabled", (bridge) => bridge.setEnv({ CLAUDE_BRIDGE_ENABLE_CONNECTORS: "off" }), false],
		["connector config disabled", (bridge) => bridge.setProvider({ enableConnectors: false }), false],
		["declarations disabled", (bridge) => bridge.setEnv({ CLAUDE_BRIDGE_CONNECTOR_DECLARE: "off" }), false],
		["scope set to none", (_bridge, id) => setSessionConnectorScope(id, "none"), true],
	]) {
		await t.test(label, async (t) => {
			const gate = gatedInventory(t);
			const bridge = fixture(t, undefined, gate.live);
			if (label === "connector config disabled") {
				bridge.setEnv({ CLAUDE_BRIDGE_ENABLE_CONNECTORS: undefined });
				bridge.setProvider({ enableConnectors: true });
			}
			const id = "pending-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			const result = terminal(bridge.start(id));
			await gate.entered;
			assert.deepEqual(bridge.queries, []);
			change(bridge, id);
			gate.release();
			if (spawns) {
				assert.equal((await result)?.type, "done");
				assert.deepEqual(Object.keys(bridge.queries[0].mcpServers), ["custom-tools"]);
				assert.equal(bridge.queries[0].settings.env.ENABLE_CLAUDEAI_MCP_SERVERS, "0");
			} else {
				assertRequiredRefusal(await result);
				assert.deepEqual(bridge.queries, []);
			}
		});
	}
});

async function deferredSteer(t, change) {
	const requiresCalendarAfterEnable = change === "enable-required";
	const enabling = change === "enable" || requiresCalendarAfterEnable;
	const gate = change === "none" || change === "disable" ? gatedInventory(t) : undefined;
	const { start, turn, queries, setEnv, setProvider } = fixture(t, [gmail, calendar], gate?.live);
	const id = "steering";
	if (enabling) setEnv({ CLAUDE_BRIDGE_ENABLE_CONNECTORS: undefined });
	if (gate) setSessionConnectorScope(id, "none");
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
	assert.equal(queries[0].env.ENABLE_CLAUDEAI_MCP_SERVERS, gate || enabling ? "0" : "1");
	if (!gate && !enabling) assert.ok(queries[0].mcpServers[calendarServer]);
	if (!enabling) setSessionConnectorScope(id, gate ? "required-google-calendar" : "none");
	const replay = terminal(start(id, [
		first,
		{ role: "assistant", content: [toolCall], timestamp: Date.now() },
		{ role: "toolResult", toolCallId: toolCall.id, toolName: toolCall.name, content: [{ type: "text", text: "output" }], isError: false, timestamp: Date.now() },
		user("queued steer"),
	]));
	if (enabling) setProvider({ enableConnectors: true });
	if (requiresCalendarAfterEnable) setSessionConnectorScope(id, "required-google-calendar");
	held.release([{ type: "result", subtype: "success", result: "initial done" }]);
	if (gate) {
		await gate.entered;
		assert.equal(queries.length, 1);
		if (change === "disable") setEnv({ CLAUDE_BRIDGE_ENABLE_CONNECTORS: "off" });
		else setSessionConnectorScope(id, "none");
		gate.release();
	}
	if (change === "disable" || requiresCalendarAfterEnable) {
		assertRequiredRefusal(await replay);
		assert.equal(queries.length, 1);
		if (requiresCalendarAfterEnable) {
			assert.equal(await waitFor(() => runInRequestLane(id, () => ctx().activeQuery === null)), true);
			assert.equal((await turn(id))?.type, "done");
			assert.equal(queries.length, 2);
			assert.deepEqual(queries[1].settingSources, ["user"]);
			assert.deepEqual(Object.keys(queries[1].mcpServers), ["custom-tools", calendarServer]);
		}
		return;
	}
	assert.equal((await replay)?.type, "done");
	assert.equal(queries.length, 2);
	assert.equal(queries[1].resume, sessionId);
	assert.deepEqual(Object.keys(queries[1].mcpServers), ["custom-tools"]);
	assert.equal(queries[1].mcpServers["custom-tools"], queries[0].mcpServers["custom-tools"]);
	assert.equal(queries[1].env.ENABLE_CLAUDEAI_MCP_SERVERS, "0");
	assert.deepEqual(queries[1].settingSources, enabling ? ["user", "project"] : ["user"]);
	assert.equal(queries[1].settings.env.ENABLE_CLAUDEAI_MCP_SERVERS, "0");
	assert.equal(queries[1].strictMcpConfig, true);
	assert.equal(queries[1].hooks, undefined);
}

test("a deferred steer starts with the current Pi connector scope", { timeout: 5000 }, async (t) => {
	for (const [label, change] of [
		["scope changed before replay", undefined],
		["scope changed while inventory was pending", "none"],
		["connectors disabled while inventory was pending", "disable"],
		["connectors enabled after a steer was queued", "enable"],
		["required Calendar after a mid-turn opt-in", "enable-required"],
	]) await t.test(label, (t) => deferredSteer(t, change));
});

test("a warm Calendar cannot start another child without a new positive live read", async (t) => {
	for (const [label, next] of [
		["completed empty", () => Response.json({ results: [] })],
		["fetch failed", () => new Response(null, { status: 503 })],
	]) {
		await t.test(label, async (t) => {
			let live = () => Response.json({ results: [calendar] });
			const { root, queries, turn, fetch } = fixture(t, [calendar], () => live());
			const path = connectorCachePath(root);
			const id = "stale-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			assert.equal((await turn(id))?.type, "done");
			assert.ok(queries[0].mcpServers[calendarServer]);
			const previous = readFileSync(path);
			live = next;
			assertRequiredRefusal(await turn(id));
			assert.equal(fetch.mock.callCount(), 2);
			assert.equal(queries.length, 1);
			if (label === "completed empty") {
				assert.deepEqual(JSON.parse(readFileSync(path, "utf8")).connectors, []);
				assert.equal(readCachedConnectors(root), undefined);
			} else {
				assert.deepEqual(readFileSync(path), previous);
			}
		});
	}
});

test("a snapshot prime keeps its scheduled credential environment", { timeout: 5000 }, async (t) => {
	for (const profile of ["CLAUDE_CONFIG_DIR", "HOME"]) {
		await t.test(profile, async (t) => {
			const { root, fetch, setEnv } = fixture(t, undefined, () => Response.json({ results: [calendar] }));
			const other = join(root, "other-home");
			for (const [home, id] of [[root, "scheduled"], [other, "other"]]) {
				const dir = profile === "HOME" ? join(home, ".claude") : home;
				mkdirSync(dir, { recursive: true });
				writeFileSync(join(dir, ".credentials.json"), JSON.stringify({
					claudeAiOauth: { accessToken: id },
					oauthAccount: { organizationUuid: id },
				}));
			}
			const key = profile === "HOME" ? "<default>" : root;
			if (profile === "HOME") setEnv({ CLAUDE_CONFIG_DIR: undefined });
			assert.deepEqual(connectorServersSnapshot(), {});
			setEnv({ [profile]: other });
			assert.equal(await waitFor(() => readCachedConnectors(key)?.[0]?.name === calendar.name), true);
			assert.equal(fetch.mock.callCount(), 1);
			assert.equal(fetch.mock.calls[0].arguments[1].headers.Authorization, "Bearer scheduled");
			assert.equal(readCachedConnectors(other), undefined);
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
