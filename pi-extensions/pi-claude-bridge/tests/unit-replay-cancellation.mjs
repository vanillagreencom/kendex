import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setImmediate } from "node:timers/promises";
import { it } from "node:test";
import { heldSdkQuery } from "./lib/fake-sdk-query.mjs";
import { withBridge } from "./lib/queue-bridge.mjs";
import { piContext } from "./lib/transcript.mjs";
import { __testGetBridgeIntegrityState, __testSetSdkQueryFactory, setSessionConnectorScope, streamClaudeAgentSdk } from "../src/index.ts";
import { deleteBillingIdentityLane } from "../src/billing-identity.ts";
import { deleteSharedSessionLane, getSharedSession } from "../src/bridge-state.ts";
import { clearPackageConfigCache } from "../src/package-config.ts";
import { ctx, deleteQueryLane } from "../src/query-state.ts";
import { runInRequestLane } from "../src/request-lane.ts";
import { activeStreamIdleWatchdogs } from "../src/stream-idle-watchdog.ts";

// Pi drains a steer beside a tool result. The original SDK child completes,
// then the bridge replays the steer in a new child whose transport stays silent.
for (const { name, messages } of [
	{ name: "silent continuation", messages: [] },
	{ name: "continuation after output", messages: [{ type: "assistant", message: { content: [{ type: "text", text: "replayed output" }] } }] },
]) {
	// Hang guard for a continuation that never settles or closes its output stream.
	it(`abort ends ${name} without another SDK message`, { timeout: 30_000 }, async (t) => {
		const child = heldSdkQuery(messages);
		try {
			await withBridge(["t0"], async (bridge) => {
				const events = [];
				const stream = bridge.deliver([{ id: "t0" }], { steer: "queued steer" });
				const collecting = (async () => { for await (const event of stream) events.push(event); })();
				assert.deepEqual(bridge.query.deferredUserMessages.map((message) => message.text), ["queued steer"]);
				bridge.release();
				await child.record.entered;
				assert.equal(bridge.query.activeQuery, child.query, "the continuation owns the active child");
				const started = performance.now();
				bridge.abort();
				const teardown = bridge.query.abortedQueryTeardown;
				assert.ok(teardown, "abort records the query teardown completion");
				await Promise.all([collecting, teardown]);
				assert.equal(bridge.query.activeQuery, null, "abort releases the continuation query");
				const elapsed = performance.now() - started;
				t.diagnostic(`abort-to-ended-stream-and-released-query-ms=${elapsed.toFixed(3)}`);
				assert.equal(child.record.interruptions, 1, "abort must target the continuation");
				assert.equal(child.record.closed, true, "abort closes the continuation transport");
				assert.deepEqual(events.filter((event) => event.type === "error" || event.type === "done").map((event) => [event.type, event.reason]), [["error", "aborted"]]);
				assert.equal(events.at(-1).error.stopReason, "aborted");
				assert.equal(activeStreamIdleWatchdogs.has(bridge.query), false, "teardown released the watchdog");
				assert.equal(__testGetBridgeIntegrityState().sharedSession?.needsRebuild, true, "the interrupted replay must rebuild from Pi history");
				child.release([{ type: "result", subtype: "success", result: "late output" }]);
				await setImmediate();
				assert.equal(events.at(-1).error.stopReason, "aborted", "late SDK messages cannot replace the aborted outcome");
			}, { continuationQuery: () => child.query });
		} finally { child.release(); }
	});
}

async function withCalendarReplay(t, run) {
	const root = mkdtempSync(join(tmpdir(), "bridge-replay-"));
	const sessionId = "calendar-replay";
	const env = {
		CLAUDE_CONFIG_DIR: root,
		PI_CODING_AGENT_DIR: root,
		CLAUDE_BRIDGE_ISOLATED: "1",
		CLAUDE_BRIDGE_ENABLE_CONNECTORS: "1",
		CLAUDE_BRIDGE_CONNECTOR_DECLARE: "on",
		CLAUDE_BRIDGE_STREAM_IDLE_TIMEOUT: "1s",
	};
	const previous = Object.fromEntries(Object.keys(env).map((key) => [key, process.env[key]]));
	const abort = new AbortController();
	const entered = Promise.withResolvers();
	const inventory = Promise.withResolvers();
	const releaseInventory = () => inventory.resolve(Response.json({
		results: [{ name: "Google Calendar", installState: "connected", installedServerId: "fixture-calendar" }],
	}));
	const tool = { name: "echo", description: "Return a value", parameters: { type: "object", properties: {} } };
	const toolCall = { type: "toolCall", id: "queued-call", name: tool.name, arguments: {} };
	const original = heldSdkQuery([
		{ type: "system", subtype: "init", session_id: "offline-replay" },
		{ type: "assistant", message: { content: [{ type: "tool_use", id: toolCall.id, name: "mcp__custom-tools__echo", input: {} }] } },
	]);
	const child = heldSdkQuery();
	const queries = [];
	const inLane = (fn) => runInRequestLane(sessionId, fn);
	try {
		Object.assign(process.env, env);
		clearPackageConfigCache();
		writeFileSync(join(root, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "offline-fixture" } }));
		writeFileSync(join(root, ".claude.json"), JSON.stringify({ oauthAccount: { organizationUuid: "fixture-org" } }));
		t.mock.method(globalThis, "fetch", (_url, { signal }) => {
			entered.resolve(signal);
			return inventory.promise;
		});
		__testSetSdkQueryFactory(({ options }) => {
			queries.push(options);
			return queries.length === 1 ? original.query : child.query;
		});
		setSessionConnectorScope(sessionId, "none");
		const start = (messages) => streamClaudeAgentSdk(
			{ id: "claude-haiku-4-5", api: "claude-bridge", provider: "pi-claude", cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } },
			piContext({ messages, tools: [tool] }),
			{ sessionId, cwd: root, signal: abort.signal },
		);
		const first = { role: "user", content: "start query" };
		const opening = start([first]);
		await original.record.entered;
		assert.equal((await opening.result()).stopReason, "toolUse");
		setSessionConnectorScope(sessionId, "required-google-calendar");

		t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: Date.now() });
		const replay = start([
			first,
			{ role: "assistant", content: [toolCall], timestamp: Date.now() },
			{ role: "toolResult", toolCallId: toolCall.id, toolName: toolCall.name, content: [{ type: "text", text: "output" }], isError: false, timestamp: Date.now() },
			{ role: "user", content: "queued steer", timestamp: Date.now() },
		]);
		const events = [];
		const collecting = (async () => { for await (const event of replay) events.push(event); })();
		original.release([{ type: "result", subtype: "success", result: "original output" }]);
		const inventorySignal = await entered.promise;
		assert.ok(inventorySignal instanceof AbortSignal);
		await run({ abort, child, collecting, events, inLane, queries, releaseInventory });
	} finally {
		abort.abort();
		original.release();
		child.release();
		releaseInventory();
		await setImmediate();
		t.mock.timers.reset();
		setSessionConnectorScope(sessionId, "account-default");
		deleteQueryLane(sessionId);
		deleteSharedSessionLane(sessionId);
		deleteBillingIdentityLane(sessionId);
		__testSetSdkQueryFactory();
		for (const [key, value] of Object.entries(previous)) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		clearPackageConfigCache();
		rmSync(root, { recursive: true, force: true });
	}
}

it("Calendar inventory wait is not SDK stream idle", { timeout: 5000 }, async (t) => {
	for (const outcome of ["continue after inventory", "abort during inventory"]) {
		await t.test(outcome, (t) => withCalendarReplay(t, async ({ abort, child, collecting, events, inLane, queries, releaseInventory }) => {
			const terminal = () => events.filter((event) => event.type === "error" || event.type === "done");
			assert.equal(queries.length, 1, "the continuation is waiting for inventory");
			t.mock.timers.tick(2000);
			await setImmediate();
			assert.deepEqual(terminal().map(({ type, reason }) => [type, reason]), [], "inventory wait must not end the stream");
			assert.equal(queries.length, 1);

			if (outcome === "abort during inventory") {
				abort.abort();
				await collecting;
				await setImmediate();
				assert.equal(inLane(ctx).activeQuery, null, "abort releases the lane before inventory returns");
				assert.deepEqual(terminal().map(({ type, reason }) => [type, reason]), [["error", "aborted"]]);
				releaseInventory();
				await setImmediate();
				assert.equal(queries.length, 1, "late inventory must not launch a cancelled child");
				return;
			}

			releaseInventory();
			await child.record.entered;
			assert.equal(queries[1].mcpServers["claude.ai Google Calendar"].id, "fixture-calendar");
			t.mock.timers.tick(999);
			await setImmediate();
			assert.equal(child.record.interruptions, 0);
			assert.deepEqual(terminal(), [], "the continuation has its own full idle budget");
			t.mock.timers.tick(1);
			await collecting;
			await setImmediate();
			assert.deepEqual(terminal().map(({ type, reason, error }) => [type, reason, error.rateLimitType]), [["error", "error", "stream_idle"]]);
			assert.equal(child.record.interruptions, 1, "the watchdog targets the silent continuation");
			assert.equal(child.record.closed, true);
			assert.equal(inLane(ctx).activeQuery, null, "the timeout releases the query even with a blocked iterator");
			assert.equal(activeStreamIdleWatchdogs.has(inLane(ctx)), false);
			assert.equal(inLane(getSharedSession)?.needsRebuild, true);
		}));
	}
});

it("a completed replay keeps its successful outcome when Escape arrives later", { timeout: 5000 }, async () => {
	await withBridge(["t0"], async (bridge) => {
		const events = [];
		const stream = bridge.deliver([{ id: "t0" }], { steer: "queued steer" });
		const collecting = (async () => { for await (const event of stream) events.push(event); })();
		await bridge.finish();
		await collecting;
		bridge.abort();
		assert.deepEqual(events.filter((event) => event.type === "error" || event.type === "done").map((event) => [event.type, event.reason]), [["done", "stop"]]);
		assert.equal(events.at(-1).message.stopReason, "stop");
	});
});
