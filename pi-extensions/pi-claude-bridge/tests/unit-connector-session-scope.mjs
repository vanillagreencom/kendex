import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { openSession } from "cc-session-io";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { InMemoryTransport } from "@modelcontextprotocol/sdk/inMemory.js";
import {
	__testSetSdkQueryFactory,
	onPiHistoryReplaced,
	setSessionConnectorScope,
	streamClaudeAgentSdk,
} from "../src/index.ts";
import { writeCachedConnectors } from "../src/connector-cache.ts";
import { clearPackageConfigCache } from "../src/package-config.ts";
import { ctx, deleteQueryLane } from "../src/query-state.ts";
import { deleteSharedSessionLane } from "../src/bridge-state.ts";
import { deleteBillingIdentityLane } from "../src/billing-identity.ts";
import { runInRequestLane } from "../src/request-lane.ts";
import { answerSdkQuery } from "./lib/fake-sdk-query.mjs";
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

function fixture(t, inventory) {
	const root = mkdtempSync(join(tmpdir(), "bridge-connector-scope-"));
	const env = {
		CLAUDE_CONFIG_DIR: root,
		PI_CODING_AGENT_DIR: root,
		CLAUDE_BRIDGE_ISOLATED: "1",
		CLAUDE_BRIDGE_ENABLE_CONNECTORS: "1",
		CLAUDE_BRIDGE_CONNECTOR_DECLARE: "on",
		CLAUDE_BRIDGE_CONNECTOR_WRITE: undefined,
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
	t.mock.method(globalThis, "fetch", async () => new Response(null, { status: 503 }));
	if (inventory) assert.equal(writeCachedConnectors(inventory, root), true);
	const queries = [];
	__testSetSdkQueryFactory(({ options }) => {
		queries.push(options);
		return answerSdkQuery("fixture reply", options.resume ?? randomUUID());
	});
	return {
		root, queries,
		async turn(id, messages = [user("fixture prompt")]) {
			sessions.add(id);
			const events = [];
			for await (const event of streamClaudeAgentSdk(model, piContext({ messages, tools: [tool] }), { sessionId: id, cwd: root })) {
				events.push(event);
			}
			assert.equal(await waitFor(() => runInRequestLane(id, () => ctx().activeQuery === null)), true);
			return events.at(-1);
		},
	};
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
			assert.deepEqual(
				{ type: result?.type, reason: result?.error?.rawStopReason },
				{ type: "error", reason: "required_connector_unavailable" },
			);
			assert.deepEqual(queries, []);
		});
	}
});
