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
import { CLAUDE_ACCOUNT_ROUTER_SYMBOL } from "../src/account-router.ts";
import { registerBridgeCommands } from "../src/bridge-commands.ts";
import { clearPackageConfigCache } from "../src/package-config.ts";
import { buildClaudeQueryOptions } from "../src/query-options.ts";
import { __testQueryLaneCount, ctx, deleteQueryLane } from "../src/query-state.ts";
import { deleteSharedSessionLane, getSharedSession, setExtensionApi, setSharedSession } from "../src/bridge-state.ts";
import { deleteBillingIdentityLane } from "../src/billing-identity.ts";
import { runInRequestLane } from "../src/request-lane.ts";
import { answerSdkQuery, fakeSdkQuery, heldSdkQuery } from "./lib/fake-sdk-query.mjs";
import { simulateKeychain } from "./lib/offline-keychain.mjs";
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
const listCalendarEvents = "mcp__claude_ai_Google_Calendar__list_events";

function sdkToolResultMessages(id, name, is_error) {
	return [
		{ type: "assistant", message: { content: [{ type: "tool_use", id, name, input: {} }] } },
		{ type: "user", message: { content: [{ type: "tool_result", tool_use_id: id, is_error, content: "fixture" }] } },
	];
}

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

function fixture(t, inventory, live = () => inventory ? Response.json({ results: inventory }) : new Response(null, { status: 503 }), keychain) {
	if (keychain) simulateKeychain(t, { read: keychain });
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
		CLAUDE_SECURESTORAGE_CONFIG_DIR: undefined,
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

function assertRequiredRefusal(result, cause) {
	assert.deepEqual(
		{ type: result?.type, reason: result?.error?.rawStopReason },
		{ type: "error", reason: "required_connector_unavailable" },
	);
	if (cause !== undefined) assert.equal(result.error.requiredConnectorCause, cause);
}

function assertCalendarCounts(event, callCount, errorCount, pendingCount = 0) {
	const output = event.type === "error" ? event.error : event.message;
	assert.deepEqual(output.requiredConnector, { name: calendarServer, callCount, errorCount, pendingCount });
}

function assertFixturePrompt(first) {
	assert.equal(first?.done, false, "the SDK receives a streamed prompt");
	assert.equal(first.value.message.role, "user");
	assert.equal(first.value.message.content, "fixture prompt");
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
			assertRequiredRefusal(result, inventory === undefined ? "inventory" : "calendar");
			assert.deepEqual(queries, []);
		});
	}
});

test("an all-unknown required inventory leaves the account-default declaration cache intact", async (t) => {
	const { root, queries, turn } = fixture(t, [calendar, gmail], () => Response.json({
		results: [{ ...calendar, installState: undefined }, { ...gmail, installState: "unknown" }],
	}));
	const id = "unknown-inventory";
	const cachePath = connectorCachePath(root);
	const before = readFileSync(cachePath);
	setSessionConnectorScope(id, "required-google-calendar");
	assertRequiredRefusal(await turn(id), "inventory");
	assert.deepEqual(readFileSync(cachePath), before);
	assert.deepEqual(queries, []);

	setSessionConnectorScope(id, "account-default");
	assert.equal((await turn(id))?.type, "done");
	assert.equal(queries[0].mcpServers[calendarServer]?.id, calendar.installedServerId);
	assert.equal(queries[0].mcpServers[gmailServer]?.id, gmail.installedServerId);
});

function rejectedInventory(unreadable) {
	const stream = unreadable ? new ReadableStream({ start: (controller) => controller.error(new Error("fixture body disconnected")) }) : null;
	return new Response(stream, { status: 401 });
}

test("required Calendar renews a rejected Claude token before resolving the inventory", { timeout: 5000 }, async (t) => {
	for (const row of [
		{ name: "renewal joins a background inventory read", prime: true, renew: true, calendar: true },
		{ name: "managed renewal ignores the previous account’s secure-store override", unreadable: true, renew: true, calendar: true, retainedOverride: true },
		{ name: "renewal can move the login from a file to Keychain", renew: true, calendar: true, keychain: "renewed" },
		{ name: "renewal can use a fresh file login when Keychain becomes unavailable", renew: true, calendar: true, keychain: "unavailable-after-renewal" },
		{ name: "renewal reports unavailable Keychain when the remaining file token was rejected", cause: "keychain", keychain: "unavailable-after-renewal" },
		{ name: "renewal reports unavailable Keychain when the replacement file token is rejected", renew: true, replacementStatus: 401, cause: "keychain", keychain: "unavailable-after-renewal" },
		{ name: "the retry reports inventory failure despite unavailable Keychain", renew: true, replacementStatus: 503, cause: "inventory", keychain: "unavailable-after-renewal" },
		{ name: "the credential owner rejects the login", sdkRejection: true, cause: "authentication" },
		{ name: "the renewed login has no Calendar", renew: true, cause: "calendar" },
		{ name: "the renewed token is also rejected with an unreadable 401 body", renew: true, replacementStatus: 401, unreadable: true, cause: "authentication" },
		{ name: "the configured Claude executable is missing", missingExecutable: true, cause: "refreshLaunch" },
		{ name: "a failed launch takes precedence over unavailable Keychain", missingExecutable: true, cause: "refreshLaunch", keychain: "unavailable" },
		{ name: "the Claude renewal command reaches its deadline", deadline: true, cause: "refreshTimeout" },
	]) {
		await t.test(row.name, async (t) => {
			const entered = Promise.withResolvers();
			const rejected = Promise.withResolvers();
			let renewalFinished = false;
			const readKeychain = row.keychain ? () => {
				if (row.keychain === "unavailable" || (row.keychain === "unavailable-after-renewal" && renewalFinished)) {
					return { error: Object.assign(new Error(), { code: "ETIMEDOUT" }), status: null };
				}
				if (row.keychain === "renewed" && renewalFinished) return keychainLogin("renewed-fixture");
				return { status: 44 };
			} : undefined;
			const { root, turn, fetch, setEnv, setProvider } = fixture(t, [calendar], (_url, { headers }) => {
				if (headers.Authorization === "Bearer offline-fixture" || headers.Authorization === "Bearer alternate-fixture") {
					entered.resolve();
					return rejected.promise;
				}
				assert.equal(headers.Authorization, "Bearer renewed-fixture");
				if (row.replacementStatus === 401) return rejectedInventory(row.unreadable);
				if (row.replacementStatus) return new Response(null, { status: row.replacementStatus });
				return Response.json({ results: row.calendar ? [calendar] : [gmail] });
			}, readKeychain);
			const other = join(root, "different-profile");
			mkdirSync(other);
			setEnv({ CLAUDE_CODE_OAUTH_TOKEN: "offline-fixture" });
			let restoreRouter;
			if (row.retainedOverride) {
				writeFileSync(join(other, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "alternate-fixture" } }));
				setEnv({ CLAUDE_CONFIG_DIR: other, CLAUDE_SECURESTORAGE_CONFIG_DIR: other });
				restoreRouter = installRouter(t, {
					acquire: () => ({ profileId: "managed", label: "Managed", configDir: root }),
					recordIdentity() {},
					recordUsage() {},
				});
			}
			if (row.missingExecutable) setProvider({ pathToClaudeCodeExecutable: join(root, "missing-claude") });
			const requests = [];
			const usage = heldSdkQuery();
			t.after(() => usage.release());
			if (row.deadline) t.mock.timers.enable({ apis: ["setTimeout"] });
			__testSetSdkQueryFactory(({ prompt, options }) => {
				const firstInput = typeof prompt === "string" ? undefined : prompt[Symbol.asyncIterator]().next();
				requests.push({ usage: prompt === "/usage", options, firstInput });
				if (prompt === "/usage") {
					if (row.deadline) return usage.query;
					return {
						...answerSdkQuery("usage", randomUUID()),
						async *[Symbol.asyncIterator]() {
							if (row.sdkRejection) {
								yield { type: "assistant", error: "authentication_failed" };
								throw new Error("fixture renewal process exited");
							}
							yield { type: "result", subtype: "success" };
							renewalFinished = true;
							if (row.renew && row.keychain !== "renewed") {
								writeFileSync(join(options.env.CLAUDE_SECURESTORAGE_CONFIG_DIR, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "renewed-fixture" } }));
							}
						},
					};
				}
				return {
					...answerWithConnectorStatus("fixture calendar read", randomUUID(), "connected"),
					async accountInfo() { return {}; },
					async usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET() { return {}; },
				};
			});
			t.after(() => rejected.resolve(rejectedInventory(false)));
			if (row.prime) {
				primeConnectorServers(root);
				await entered.promise;
			}
			const id = "expired-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			const result = turn(id);
			await entered.promise;
			if (row.prime) setEnv({ CLAUDE_CONFIG_DIR: other });
			rejected.resolve(rejectedInventory(row.unreadable));
			if (row.deadline) {
				await usage.record.entered;
				t.mock.timers.tick(10_000);
			}
			const outcome = await result;
			if (row.retainedOverride) assert.equal(fetch.mock.calls[0].arguments[1].headers.Authorization, "Bearer offline-fixture");
			if (row.cause) assertRequiredRefusal(outcome, row.cause);
			else assert.equal(outcome?.type, "done");
			assert.deepEqual(requests.map(({ usage }) => usage), row.calendar ? [true, false] : row.missingExecutable ? [] : [true]);
			if (!row.missingExecutable) {
				assert.equal(requests[0].options.env.CLAUDE_CONFIG_DIR, root);
				assert.equal(requests[0].options.env.CLAUDE_SECURESTORAGE_CONFIG_DIR, root);
				assert.equal(requests[0].options.env.CLAUDE_CODE_OAUTH_TOKEN, undefined);
				assert.equal(requests[0].options.env.ENABLE_CLAUDEAI_MCP_SERVERS, "0");
				assert.equal(requests[0].options.persistSession, false);
			}
			if (row.deadline) assert.equal(usage.record.closed, true);
			assert.equal(fetch.mock.callCount(), row.renew ? 2 : 1);
			if (row.calendar) {
				assertFixturePrompt(await requests[1].firstInput);
				assert.ok(requests[1].options.mcpServers[calendarServer]);
				assert.equal(requests[1].options.env.CLAUDE_SECURESTORAGE_CONFIG_DIR, root);
				assert.equal(requests[1].options.env.CLAUDE_CODE_OAUTH_TOKEN, undefined);
			}
			if (row.retainedOverride) {
				assert.equal((await turn(id))?.type, "done");
				assert.equal(requests[2].usage, false);
				assert.equal(requests[2].options.env.CLAUDE_CODE_OAUTH_TOKEN, undefined);
				setSessionConnectorScope(id, "none");
				restoreRouter();
				await turn(id);
				assert.equal(requests[3].options.env.CLAUDE_CODE_OAUTH_TOKEN, "offline-fixture");
				assert.equal(requests[3].options.env.CLAUDE_SECURESTORAGE_CONFIG_DIR, other);
			}
		});
	}
});

test("required Calendar fails when the SDK cannot attach the declared server", async (t) => {
	for (const { status, later, fallback, name = status } of [
		{ status: "needs-auth" }, { status: "failed" }, { name: "missing status" },
		{ status: "pending", later: "connected", name: "pending resolves before the result is accepted" },
		{ status: "pending", later: "failed", name: "pending fails before the result is accepted" },
		{ status: "pending", later: "failed", fallback: true, name: "managed fallback cannot succeed when pending Calendar fails" },
	]) {
		await t.test(name, async (t) => {
			const { root, turn } = fixture(t, [calendar]);
			const router = globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
			const restoreRouter = () => {
				if (router === undefined) delete globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
				else globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = router;
			};
			let rejected = 0;
			if (fallback) {
				globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = {
					version: 1,
					acquire: () => ({ profileId: "calendar", label: "Calendar", configDir: root }),
					recordRateLimit: () => { rejected++; },
					recordIdentity() {},
					recordUsage() {},
				};
				t.after(restoreRouter);
			}
			const declarations = [];
			let statusReads = 0;
			let firstInput;
			let inputClosedAtStatus;
			__testSetSdkQueryFactory(({ options, prompt }) => {
				declarations.push(options.mcpServers[calendarServer]);
				const answer = answerWithConnectorStatus("[]", randomUUID(), status);
				if (!later || typeof prompt === "string") return answer;
				const stream = prompt[Symbol.asyncIterator]();
				const first = stream.next();
				firstInput = first;
				let inputClosed = false;
				const end = first.then(() => stream.next()).then(({ done }) => { inputClosed = done; });
				return {
					...answer,
					async accountInfo() { return {}; },
					async usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET() { return {}; },
					async *[Symbol.asyncIterator]() {
						for await (const message of answer) {
							yield message;
							if (fallback && message.type === "system") {
								yield { type: "rate_limit_event", rate_limit_info: { status: "rejected", rateLimitType: "five_hour" } };
							}
						}
						await end;
					},
					async mcpServerStatus() {
						statusReads++;
						inputClosedAtStatus = inputClosed;
						return [{ name: calendarServer, status: later }];
					},
				};
			});
			const id = "unattached-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			const outcome = await turn(id);
			if (later === "connected") assert.equal(outcome?.type, "done");
			else assertRequiredRefusal(outcome, "calendar");
			assert.equal(statusReads, later ? 1 : 0);
			if (later) {
				assertFixturePrompt(await firstInput);
				assert.equal(inputClosedAtStatus, false, "the SDK input is still open during the MCP status check");
			}
			if (fallback) {
				assert.equal(rejected, 1);
				restoreRouter();
			}
			assert.equal(declarations[0]?.id, calendar.installedServerId);
			setSessionConnectorScope(id, "account-default");
			assert.equal((await turn(id))?.type, "done");
		});
	}
});

test("required Calendar terminal events report unique call and error counts", async (t) => {
	const success = [listCalendarEvents, false];
	const failure = [listCalendarEvents, true];
	for (const row of [
		{ name: "no Calendar calls", results: [], callCount: 0, errorCount: 0 },
		{ name: "all Calendar calls fail despite a ToolSearch success", results: [["ToolSearch", false], failure, failure], callCount: 2, errorCount: 2, refusal: true },
		{ name: "a later Calendar call succeeds", results: [failure, success], callCount: 2, errorCount: 1, repeatResult: true },
		{ name: "a later Calendar call fails after a successful read", results: [success, failure], callCount: 2, errorCount: 1 },
		{ name: "all Calendar calls succeed", results: [success, success], callCount: 2, errorCount: 0 },
	]) {
		await t.test(row.name, async (t) => {
			const { turn } = fixture(t, [calendar]);
			__testSetSdkQueryFactory(() => {
				const answer = answerWithConnectorStatus("[]", randomUUID(), "connected");
				return {
					...answer,
					async *[Symbol.asyncIterator]() {
						for await (const message of answer) {
							yield message;
							if (message.type !== "system") continue;
							for (const [i, [name, is_error]] of row.results.entries()) {
								const [call, result] = sdkToolResultMessages(`toolu_${i}`, name, is_error);
								yield call;
								yield result;
								if (row.repeatResult && i === 0) yield result;
							}
						}
					},
				};
			});
			const id = "calendar-tool-results";
			setSessionConnectorScope(id, "required-google-calendar");
			const result = await turn(id);
			if (row.refusal) assertRequiredRefusal(result, "calendar");
			else assert.equal(result?.type, "done");
			assertCalendarCounts(result, row.callCount, row.errorCount);
		});
	}
});

test("required Calendar counts survive an interruption before the SDK result", { timeout: 5000 }, async (t) => {
	for (const reason of ["error", "aborted"]) {
		await t.test(reason, async (t) => {
			const { turn } = fixture(t, [calendar]);
			const id = "interrupted-calendar";
			const messages = [
				{ type: "system", subtype: "init", session_id: randomUUID(), mcp_servers: [{ name: calendarServer, status: "connected" }] },
				...sdkToolResultMessages("calendar-1", listCalendarEvents, true),
			];
			const controller = new AbortController();
			const held = heldSdkQuery(messages);
			t.after(() => held.release());
			__testSetSdkQueryFactory(() => reason === "aborted" ? held.query : fakeSdkQuery([...messages, new Error("fixture SDK exit")]));
			setSessionConnectorScope(id, "required-google-calendar");
			const outcome = turn(id, undefined, { signal: controller.signal });
			if (reason === "aborted") {
				await held.record.entered;
				controller.abort();
			}
			const event = await outcome;
			assert.equal(event?.type, "error");
			assert.equal(event.reason, reason);
			assertCalendarCounts(event, 1, 1);
		});
	}
});

test("required Calendar counts follow Pi terminal streams across a bridged tool", { timeout: 5000 }, async (t) => {
	for (const row of [
		{ name: "successful read then no read", firstError: false },
		{ name: "failed read then no read", firstError: true, refusal: true },
		{ name: "failed read then successful read", firstError: true, retry: true },
		{ name: "failed read returns after the tool-use stream ends", firstError: true, lateResult: true, refusal: true },
	]) {
		await t.test(row.name, async (t) => {
			const { start, turn } = fixture(t, [calendar]);
			const id = "continued-calendar";
			const echo = { type: "tool_use", id: "echo-1", name: "mcp__custom-tools__echo", input: { value: "fixture" } };
			const [call, result] = sdkToolResultMessages("calendar-1", listCalendarEvents, row.firstError);
			const held = heldSdkQuery([
				{ type: "system", subtype: "init", session_id: randomUUID(), mcp_servers: [{ name: calendarServer, status: "connected" }] },
				...(row.lateResult ? [] : [call, result]),
				{ type: "assistant", message: { content: row.lateResult ? [...call.message.content, echo] : [echo] } },
				{ type: "stream_event", event: { type: "message_stop" } },
				...(row.lateResult ? [result] : []),
			]);
			t.after(() => held.release());
			__testSetSdkQueryFactory(() => held.query);
			setSessionConnectorScope(id, "required-google-calendar");
			const prompt = user("fixture prompt");
			const first = await terminal(start(id, [prompt]));
			assert.equal(first?.type, "done");
			assert.equal(first.reason, "toolUse");
			await held.record.entered;
			const second = turn(id, [prompt, first.message, {
				role: "toolResult", toolCallId: echo.id, toolName: "echo", isError: false,
				content: [{ type: "text", text: "fixture" }], timestamp: Date.now(),
			}]);
			held.release([
				...(row.retry ? sdkToolResultMessages("calendar-2", listCalendarEvents, false) : []),
				{ type: "result", subtype: "success", result: "[]" },
			]);
			const event = await second;
			if (row.refusal) assertRequiredRefusal(event, "calendar");
			else assert.equal(event?.type, "done");
			assertCalendarCounts(first, 1, row.firstError && !row.lateResult ? 1 : 0, row.lateResult ? 1 : 0);
			assertCalendarCounts(event, Number(Boolean(row.retry)), 0);
		});
	}
});

test("required Calendar refuses an environment-only Claude login without connector credentials", async (t) => {
	const { root, queries, turn, fetch, setEnv } = fixture(t, [calendar], undefined, () => ({ status: 44 }));
	rmSync(join(root, ".credentials.json"));
	rmSync(join(root, ".claude.json"));
	setEnv({ CLAUDE_CODE_OAUTH_TOKEN: "offline-fixture" });
	const id = "calendar-env-login";
	assert.equal((await turn(id))?.type, "done");
	setSessionConnectorScope(id, "required-google-calendar");
	assertRequiredRefusal(await turn(id), "credentials");
	assert.equal(fetch.mock.callCount(), 0);
	assert.equal(queries.length, 1);
});

function keychainLogin(accessToken) {
	return { status: 0, stdout: JSON.stringify({ claudeAiOauth: { accessToken } }) };
}

function installRouter(t, router) {
	const previous = globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
	globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = { version: 1, ...router };
	const restore = () => {
		if (previous === undefined) delete globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
		else globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = previous;
	};
	t.after(restore);
	return restore;
}

test("managed required Calendar selects the child’s implicit or explicit default Keychain login", async (t) => {
	for (const explicit of [false, true]) {
		await t.test(explicit ? "explicit choice" : "implicit choice", async (t) => {
			const reads = [];
			const { root, fetch, turn } = fixture(t, [calendar], undefined, (service) => {
				reads.push(service);
				return keychainLogin(service === "Claude Code-credentials" ? "implicit-fixture" : "explicit-fixture");
			});
			const configDir = explicit ? join(root, ".claude") : undefined;
			installRouter(t, {
				acquire: () => ({ profileId: "managed", label: "Managed", configDir }),
				recordIdentity() {},
				recordUsage() {},
			});
			const children = [];
			__testSetSdkQueryFactory(({ options }) => {
				children.push(options.env);
				return {
					...answerWithConnectorStatus("[]", randomUUID(), "connected"),
					async accountInfo() { return {}; },
					async usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET() { return {}; },
				};
			});
			const id = "managed-calendar-keychain";
			setSessionConnectorScope(id, "required-google-calendar");
			assert.equal((await turn(id))?.type, "done");
			assert.equal(fetch.mock.calls[0].arguments[1].headers.Authorization, `Bearer ${explicit ? "explicit" : "implicit"}-fixture`);
			assert.equal(reads.length, 1);
			assert.equal(reads[0] === "Claude Code-credentials", !explicit);
			assert.equal(children[0].CLAUDE_SECURESTORAGE_CONFIG_DIR, configDir ?? "");
		});
	}
});

test("connector inventory command uses the managed implicit Keychain login", async (t) => {
	const { fetch } = fixture(t, [calendar], undefined, (service) =>
		keychainLogin(service === "Claude Code-credentials" ? "implicit-fixture" : "explicit-fixture"));
	installRouter(t, { current: () => ({ profileId: "managed-default", label: "Managed default" }) });
	await inventoryCommand(t)();
	assert.equal(fetch.mock.callCount(), 1);
	assert.equal(fetch.mock.calls[0].arguments[1].headers.Authorization, "Bearer implicit-fixture");
});

function inventoryCommand(t) {
	const registered = Symbol.for("claude-bridge:commandsRegistered");
	const previous = globalThis[registered];
	delete globalThis[registered];
	t.after(() => {
		if (previous === undefined) delete globalThis[registered];
		else globalThis[registered] = previous;
	});
	const commands = new Map();
	registerBridgeCommands({ registerCommand: (name, command) => commands.set(name, command) });
	return () => commands.get("pi-claude:connectors").handler("", { model, ui: { notify() {} } });
}

test("query builder fallback uses the managed implicit inventory cache", (t) => {
	const { root } = fixture(t, undefined, undefined, () => ({ status: 44 }));
	assert.equal(writeCachedConnectors([calendar], "<default>"), true);
	assert.equal(writeCachedConnectors([gmail], join(root, ".claude")), true);
	const { queryOptions } = buildClaudeQueryOptions({
		cwd: root, queryModel: model, bridgeConfig: {}, account: { profileId: "managed-default", label: "Managed default" },
	});
	assert.equal(queryOptions.env.CLAUDE_CONFIG_DIR, undefined);
	assert.equal(queryOptions.mcpServers?.[calendarServer]?.id, calendar.installedServerId);
	assert.equal(queryOptions.mcpServers?.[gmailServer], undefined);
});

test("Linux managed default never borrows a token from HOME", async (t) => {
	for (const caller of ["required turn", "inventory command", "query builder"]) {
		await t.test(caller, async (t) => {
			simulateKeychain(t, { platform: "linux" });
			const { root, fetch, turn, queries } = fixture(t, undefined, () => Response.json({ results: [calendar] }));
			// HOME has an alternate login from the fixture. The default store has
			// organization metadata but deliberately no token.
			mkdirSync(join(root, ".claude"));
			writeFileSync(join(root, ".claude", ".claude.json"), JSON.stringify({ oauthAccount: { organizationUuid: "default-org" } }));
			const account = { profileId: "managed-default", label: "Managed default" };
			installRouter(t, { acquire: () => account, current: () => account, recordIdentity() {}, recordUsage() {} });
			if (caller === "required turn") {
				const id = "default-without-token";
				setSessionConnectorScope(id, "required-google-calendar");
				const result = await turn(id);
				assert.equal(fetch.mock.callCount(), 0);
				assertRequiredRefusal(result, "credentials");
				assert.deepEqual(queries, []);
			} else if (caller === "inventory command") {
				await inventoryCommand(t)();
			} else {
				const { queryOptions } = buildClaudeQueryOptions({ cwd: root, queryModel: model, bridgeConfig: {}, account });
				assert.equal(queryOptions.mcpServers?.[calendarServer], undefined);
				// The query builder primes in a microtask if it finds credentials.
				await Promise.resolve();
			}
			assert.equal(fetch.mock.callCount(), 0);
		});
	}
});

test("inventory command and ordinary query follow the secure store instead of the config directory", async (t) => {
	for (const caller of ["inventory command", "ordinary query"]) {
		await t.test(caller, async (t) => {
			simulateKeychain(t, { platform: "linux" });
			const response = () => Response.json({ results: [calendar] });
			const { root, fetch, setEnv, turn, queries } = fixture(t, [gmail], response);
			const secureDir = join(root, "secure");
			mkdirSync(secureDir);
			writeFileSync(join(secureDir, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "secure-fixture" } }));
			setEnv({ CLAUDE_SECURESTORAGE_CONFIG_DIR: secureDir });
			if (caller === "inventory command") {
				await inventoryCommand(t)();
				assert.equal(fetch.mock.calls[0].arguments[1].headers.Authorization, "Bearer secure-fixture");
			} else {
				assert.equal((await turn("secure-store-query"))?.type, "done");
				assert.equal(queries[0].env.CLAUDE_CONFIG_DIR, root);
				assert.equal(queries[0].env.CLAUDE_SECURESTORAGE_CONFIG_DIR, secureDir);
				assert.equal(queries[0].mcpServers[gmailServer], undefined);
				assert.ok(await waitFor(() => connectorServersSnapshot(root)[calendarServer]?.id === calendar.installedServerId));
				assert.equal(fetch.mock.calls[0].arguments[1].headers.Authorization, "Bearer secure-fixture");
				assert.equal((await turn("secure-store-query"))?.type, "done");
				assert.equal(queries[1].mcpServers[calendarServer]?.id, calendar.installedServerId);
				assert.deepEqual(readCachedConnectors(root).map(({ name }) => name), [gmail.name]);
				assert.equal(readCachedConnectors(secureDir), undefined);
			}
		});
	}
});

test("a decomposed config directory keeps its version-2 connector snapshot", async (t) => {
	simulateKeychain(t, { platform: "linux" });
	const { root, fetch, setEnv } = fixture(t, undefined, () => Response.json({ results: [calendar] }));
	const rawDir = join(root, "cafe\u0301");
	const storeDir = join(root, "caf\u00e9");
	mkdirSync(storeDir);
	writeFileSync(join(storeDir, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "normalized-fixture" } }));
	writeFileSync(join(storeDir, ".claude.json"), JSON.stringify({ oauthAccount: { organizationUuid: "fixture-org" } }));
	setEnv({ CLAUDE_CONFIG_DIR: rawDir });
	assert.equal(writeCachedConnectors([gmail], rawDir), true);
	assert.equal(connectorServersSnapshot(rawDir)[gmailServer]?.id, gmail.installedServerId);
	assert.ok(await waitFor(() => readCachedConnectors(rawDir)?.[0]?.name === calendar.name));
	assert.equal(fetch.mock.callCount(), 1);
	assert.equal(fetch.mock.calls[0].arguments[1].headers.Authorization, "Bearer normalized-fixture");
	assert.equal(readCachedConnectors(storeDir), undefined);
});

test("required Calendar signals an unavailable Keychain before inventory or after renewal", async (t) => {
	for (const renewal of [false, true]) {
		await t.test(renewal ? "readback after renewal" : "initial read", async (t) => {
			let renewed = false;
			const { root, fetch, turn } = fixture(t, undefined, () => rejectedInventory(false), () =>
				renewal && !renewed ? keychainLogin("expired-fixture") : { error: Object.assign(new Error(), { code: "ETIMEDOUT" }), status: null });
			rmSync(join(root, ".claude.json"));
			const requests = [];
			__testSetSdkQueryFactory(({ prompt }) => {
				requests.push(prompt);
				return {
					...answerSdkQuery("usage", randomUUID()),
					async *[Symbol.asyncIterator]() {
						renewed = true;
						yield { type: "result", subtype: "success" };
					},
				};
			});
			const id = "keychain-unavailable";
			setSessionConnectorScope(id, "required-google-calendar");
			assertRequiredRefusal(await turn(id), "keychain");
			assert.deepEqual(requests, renewal ? ["/usage"] : []);
			assert.equal(fetch.mock.callCount(), renewal ? 1 : 0);
		});
	}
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
		release: (result = Response.json({ results: [gmail, calendar] })) => inventory.resolve(result),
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
	const permissionChanges = [
		{ label: "connector environment disabled", change: (bridge) => bridge.setEnv({ CLAUDE_BRIDGE_ENABLE_CONNECTORS: "off" }) },
		{ label: "connector config disabled", configured: true, change: (bridge) => bridge.setProvider({ enableConnectors: false }) },
		{ label: "declarations disabled", change: (bridge) => bridge.setEnv({ CLAUDE_BRIDGE_CONNECTOR_DECLARE: "off" }) },
	];
	for (const { label, change, configured, http, spawns } of [
		...permissionChanges.map((row) => ({ ...row, http: 200 })),
		...permissionChanges.map((row) => ({ ...row, http: 401 })),
		{ label: "scope set to none", http: 401, spawns: true, change: (_bridge, id) => setSessionConnectorScope(id, "none") },
	]) {
		await t.test(`HTTP ${http}: ${label}`, async (t) => {
			const gate = gatedInventory(t);
			const bridge = fixture(t, undefined, gate.live);
			if (configured) {
				bridge.setEnv({ CLAUDE_BRIDGE_ENABLE_CONNECTORS: undefined });
				bridge.setProvider({ enableConnectors: true });
			}
			const id = "pending-calendar";
			setSessionConnectorScope(id, "required-google-calendar");
			const result = terminal(bridge.start(id));
			await gate.entered;
			assert.deepEqual(bridge.queries, []);
			change(bridge, id);
			gate.release(http === 401 ? rejectedInventory(false) : Response.json({ results: [calendar] }));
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
		return queries.length === 1 ? held.query : answerWithConnectorStatus("replayed steer", sessionId, "connected");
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
		gate.release(rejectedInventory(false));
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

test("a required Calendar request owns its credential renewal", { timeout: 5000 }, async (t) => {
	for (const row of [
		{ name: "the only caller aborts before HTTP 401" },
		{ name: "the only caller aborts an active renewal", active: true },
		{ name: "a second required session renews independently after the first aborts", active: true, secondScope: "required-google-calendar" },
		{ name: "a revoked session cannot keep the first caller's renewal alive", active: true, secondScope: "none" },
		{ name: "an already renewed token needs no child", alreadyRenewed: true },
	]) {
		await t.test(row.name, async (t) => {
			const entered = Promise.withResolvers();
			const response = Promise.withResolvers();
			const bodyRead = Promise.withResolvers();
			const { root, start, fetch } = fixture(t, undefined, (_url, { headers }) => {
				if (headers.Authorization === "Bearer renewed-fixture") return Response.json({ results: [calendar] });
				entered.resolve();
				return response.promise;
			});
			const rejected = rejectedInventory(false);
			t.mock.method(rejected, "text", async () => { bodyRead.resolve(); return ""; });
			t.after(() => response.resolve(rejected));
			const children = [];
			const renewals = [heldSdkQuery(), heldSdkQuery()];
			t.after(() => renewals.forEach((usage) => usage.release()));
			let renewalsStarted = 0;
			__testSetSdkQueryFactory(({ prompt, options }) => {
				children.push(prompt === "/usage");
				return prompt === "/usage"
					? renewals[renewalsStarted++].query
					: answerWithConnectorStatus("[]", options.resume ?? randomUUID(), "connected");
			});
			const writeRenewedToken = () => writeFileSync(join(root, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "renewed-fixture" } }));
			const controller = new AbortController();
			setSessionConnectorScope("first", "required-google-calendar");
			const first = terminal(start("first", undefined, { signal: controller.signal }));
			await entered.promise;
			let second;
			if (row.secondScope) {
				setSessionConnectorScope("second", "required-google-calendar");
				second = terminal(start("second"));
				setSessionConnectorScope("second", row.secondScope);
				if (row.secondScope === "none") renewals[1].release();
			}
			if (row.alreadyRenewed) {
				writeRenewedToken();
				// Let an unexpected renewal finish so the child count detects it.
				renewals[0].release();
				response.resolve(rejected);
				assert.equal((await first)?.type, "done");
				assert.deepEqual(children, [false]);
				assert.equal(fetch.mock.callCount(), 2);
				return;
			}
			if (row.active) {
				response.resolve(rejected);
				await renewals[0].record.entered;
			}
			controller.abort();
			assert.equal((await first)?.reason, "aborted");
			response.resolve(rejected);
			await bodyRead.promise;
			// Run the continuations of the controlled response and cancellation.
			await new Promise(setImmediate);
			assert.equal(renewals[0].record.closed, Boolean(row.active), "the first request closes only its own renewal child");
			if (row.secondScope === "required-google-calendar") {
				assert.equal(renewalsStarted, 2, "the second request has its own renewal child");
				await renewals[1].record.entered;
				assert.equal(renewals[1].record.closed, false);
				writeRenewedToken();
				renewals[1].release();
				assert.equal((await second)?.type, "done");
				assert.deepEqual(children, [true, true, false]);
				assert.equal(fetch.mock.callCount(), 2, "the requests shared the initial 401 read");
			} else if (row.secondScope === "none") {
				assert.equal((await second)?.type, "done");
				assert.deepEqual(children, [true, false]);
				assert.equal(fetch.mock.callCount(), 1);
			} else {
				assert.deepEqual(children, row.active ? [true] : []);
				assert.equal(fetch.mock.callCount(), 1);
			}
		});
	}
});

test("a renewed Calendar request reads with its replacement token while another session's expired-token read is in flight", { timeout: 5000 }, async (t) => {
	const secondEntered = Promise.withResolvers();
	const secondResponse = Promise.withResolvers();
	let expiredReads = 0;
	const { root, start } = fixture(t, undefined, (_url, { headers }) => {
		if (headers.Authorization === "Bearer renewed-fixture") return Response.json({ results: [calendar] });
		if (++expiredReads === 1) return rejectedInventory(false);
		secondEntered.resolve();
		return secondResponse.promise;
	});
	t.after(() => secondResponse.resolve(rejectedInventory(false)));
	const renewal = heldSdkQuery();
	t.after(() => renewal.release());
	const children = [];
	__testSetSdkQueryFactory(({ prompt, options }) => {
		children.push(prompt === "/usage");
		if (prompt === "/usage") return renewal.query;
		assert.ok(options.mcpServers[calendarServer]);
		return answerWithConnectorStatus("fixture calendar read", options.resume ?? randomUUID(), "connected");
	});
	setSessionConnectorScope("first", "required-google-calendar");
	const first = terminal(start("first"));
	await renewal.record.entered;
	setSessionConnectorScope("second", "required-google-calendar");
	const second = terminal(start("second"));
	await secondEntered.promise;
	writeFileSync(join(root, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "renewed-fixture" } }));
	renewal.release();
	assert.equal(await waitFor(() => renewal.record.closed), true);
	// Let the first request issue its retry before the expired read answers.
	await new Promise(setImmediate);
	secondResponse.resolve(rejectedInventory(false));
	const outcome = await first;
	assert.equal(outcome?.type, "done", outcome?.error?.errorMessage);
	assert.equal((await second)?.type, "done");
	assert.deepEqual(children.filter(Boolean), [true], "the replacement token needs no second renewal");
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

const firstCalendarId = "fixture-calendar-one";
const secondCalendarId = "fixture-calendar-two";
const calendarTool = (name) => `mcp__claude_ai_Google_Calendar__${name}`;
const calendarInput = { calendarId: firstCalendarId };

test("calendar ID list blocks the tool call if hook dispatch fails", async (t) => {
	const { queries, turn } = fixture(t, [calendar]);
	const id = "calendar-list-hook-dispatch";
	setSessionConnectorScope(id, "required-google-calendar", [firstCalendarId]);
	assert.equal((await turn(id))?.type, "done");
	assert.equal(queries[0].hooks.PreToolUse[0].onFailure, "block");
});

async function preToolUse(options, name, input) {
	const outputs = await Promise.all(options.hooks.PreToolUse.flatMap(({ hooks }) => hooks.map((hook) =>
		hook({ hook_event_name: "PreToolUse", tool_name: name, tool_input: input, tool_use_id: "fixture" },
			"fixture", { signal: new AbortController().signal }))));
	return outputs.find(({ hookSpecificOutput }) => hookSpecificOutput?.permissionDecision === "deny")?.hookSpecificOutput;
}

async function assertCalendarDenied(options, name, input) {
	const outcome = await preToolUse(options, name, input);
	assert.equal(outcome?.permissionDecision, "deny", name);
	// The CLI delivers this text to the model as the tool error and retry instruction.
	assert.match(outcome.permissionDecisionReason, /calendarId.*calendars.*request/i);
	for (const id of [firstCalendarId, secondCalendarId, "primary"]) {
		assert.equal(outcome.permissionDecisionReason.includes(id), false);
	}
}

const calendarReadRows = [
	["list_events fields and an outside ID", listCalendarEvents, { calendarId: secondCalendarId }, {
		...calendarInput, startTime: "2026-01-01T00:00:00Z", endTime: "2026-01-02T00:00:00Z",
		timeZone: "UTC", pageSize: 1, pageToken: "fixture-page", orderBy: "startTime",
		fullText: "fixture text", eventType: "default", eventTypeFilter: ["default"],
	}],
	["get_event fields and an outside ID", calendarTool("get_event"), { calendarId: secondCalendarId, eventId: "fixture-event" },
		{ ...calendarInput, eventId: "fixture-event" }],
	["missing calendarId", listCalendarEvents, {}],
	["inherited calendarId", listCalendarEvents, Object.create(calendarInput)],
	["array calendarId", listCalendarEvents, { calendarId: [firstCalendarId] }],
	["number calendarId", listCalendarEvents, { calendarId: 0 }],
	["boolean calendarId", listCalendarEvents, { calendarId: false }],
	["null calendarId", listCalendarEvents, { calendarId: null }],
	["object calendarId", listCalendarEvents, { calendarId: { id: firstCalendarId } }],
	["unlisted primary", listCalendarEvents, { calendarId: "primary" }],
	["listed primary and an outside ID", listCalendarEvents, { calendarId: secondCalendarId }, { calendarId: "primary" }, ["primary"]],
	["get_event field on list_events", listCalendarEvents, { ...calendarInput, eventId: "fixture-event" }],
	["list_events field on get_event", calendarTool("get_event"), { ...calendarInput, eventId: "fixture-event", pageSize: 1 }],
	["non-object input", listCalendarEvents, firstCalendarId],
	["null input", listCalendarEvents, null],
	["array input with an allowed ID", listCalendarEvents, Object.assign([], calendarInput)],
	["exception reading input fields", listCalendarEvents, new Proxy(calendarInput, {
		ownKeys() { throw new Error("unreadable input fields"); },
	})],
	["empty list", listCalendarEvents, calendarInput, undefined, []],
];

for (const [label, name, denied, permitted, ids = [firstCalendarId]] of calendarReadRows) {
	test(`calendar ID list checks ${label}`, async (t) => {
		const { queries, turn } = fixture(t, [calendar]);
		setSessionConnectorScope(label, "required-google-calendar", ids);
		assert.equal((await turn(label))?.type, "done");
		if (permitted !== undefined) assert.equal(await preToolUse(queries[0], name, permitted), undefined);
		await assertCalendarDenied(queries[0], name, denied);
	});
}

const calendarToolRows = [
	[calendarTool("list_calendars")],
	[calendarTool("search_events")],
	[calendarTool("suggest_time")],
	[calendarTool("list_future_read")],
	[calendarTool("list_events_extra")],
	[calendarTool("create_event")],
	[calendarTool("update_event")],
	[calendarTool("delete_event")],
	[calendarTool("respond_to_event")],
	["ListMcpResources", "ToolSearch"],
	["ListMcpResourcesTool"],
	["ReadMcpResource"],
	["ReadMcpResourceTool"],
	["mcp__claude_ai_Other__list_events", "mcp__custom-tools__echo"],
];

for (const [name, permitted] of calendarToolRows) {
	test(`calendar ID list denies ${name} even with writes enabled`, async (t) => {
		const { queries, turn, setEnv } = fixture(t, [calendar]);
		setEnv({ CLAUDE_BRIDGE_CONNECTOR_WRITE: "allow" });
		setSessionConnectorScope(name, "required-google-calendar", [firstCalendarId]);
		assert.equal((await turn(name))?.type, "done");
		if (permitted !== undefined) assert.equal(await preToolUse(queries[0], permitted, {}), undefined);
		await assertCalendarDenied(queries[0], name, calendarInput);
	});
}

for (const [label, scope, ids] of [
	["string in place of an array", "required-google-calendar", firstCalendarId],
	["null in place of an array", "required-google-calendar", null],
	["empty string in the array", "required-google-calendar", [""]],
	["number in the array", "required-google-calendar", [0]],
	["sparse array", "required-google-calendar", Array(1)],
	["list with account-default", "account-default", []],
	["list with none", "none", []],
]) {
	test(`calendar ID list rejects ${label} without changing the earlier scope or list`, async (t) => {
		const { queries, turn } = fixture(t, [gmail, calendar]);
		setSessionConnectorScope(label, "required-google-calendar", [firstCalendarId]);
		await turn(label);
		assert.throws(() => setSessionConnectorScope(label, scope, ids), TypeError);
		assert.equal((await turn(label))?.type, "done");
		const options = queries.at(-1);
		assert.deepEqual(Object.keys(options.mcpServers), ["custom-tools", calendarServer]);
		assert.equal(await preToolUse(options, listCalendarEvents, calendarInput), undefined);
		await assertCalendarDenied(options, listCalendarEvents, { calendarId: secondCalendarId });
	});
}

async function assertCalendarSelection(options, allowed, denied) {
	assert.equal(await preToolUse(options, listCalendarEvents, { calendarId: allowed }), undefined);
	await assertCalendarDenied(options, listCalendarEvents, { calendarId: denied });
}

for (const rebuild of [false, true]) {
	test(`calendar ID list updates for ${rebuild ? "a history rebuild" : "the next turn"}`, async (t) => {
		const { root, queries, turn } = fixture(t, [gmail, calendar]);
		const id = "updated-calendar-list";
		const ids = [firstCalendarId];
		setSessionConnectorScope(id, "required-google-calendar", ids);
		ids[0] = secondCalendarId;
		assert.equal((await turn(id))?.type, "done");
		setSessionConnectorScope(id, "required-google-calendar", [secondCalendarId]);
		const replacement = rebuild ? [
			user("replacement history"),
			{ role: "assistant", content: [{ type: "text", text: "prior reply" }], timestamp: Date.now() },
			user("next prompt"),
		] : undefined;
		if (rebuild) runInRequestLane(id, () => onPiHistoryReplaced("session_compact"));
		assert.equal((await turn(id, replacement))?.type, "done");
		if (rebuild) {
			const imported = openSession({ sessionId: queries.at(-1).resume, projectPath: root, claudeDir: root });
			assert.match(readFileSync(imported.jsonlPath, "utf8"), /replacement history/);
		}
		await assertCalendarSelection(queries.at(-1), secondCalendarId, firstCalendarId);
		await assertCalendarSelection(queries[0], firstCalendarId, secondCalendarId);
	});
}

test("calendar ID list updates while a child waits for connector inventory", { timeout: 5000 }, async (t) => {
	const gate = gatedInventory(t);
	const { queries, start } = fixture(t, [calendar], gate.live);
	const id = "calendar-list-inventory-wait";
	setSessionConnectorScope(id, "required-google-calendar", [firstCalendarId]);
	const result = terminal(start(id));
	await gate.entered;
	assert.equal(queries.length, 0);
	setSessionConnectorScope(id, "required-google-calendar", [secondCalendarId]);
	gate.release();
	assert.equal((await result)?.type, "done");
	await assertCalendarSelection(queries[0], secondCalendarId, firstCalendarId);
});

test("calendar ID list updates for a deferred steer and stays fixed for its running child", { timeout: 5000 }, async (t) => {
	const { queries, start } = fixture(t, [calendar]);
	const id = "calendar-list-deferred-steer";
	const sessionId = randomUUID();
	const toolCall = { type: "toolCall", id: "queued-call", name: "echo", arguments: { value: "input" } };
	const held = heldSdkQuery([
		{ type: "system", subtype: "init", session_id: sessionId, mcp_servers: [{ name: calendarServer, status: "connected" }] },
		{ type: "assistant", message: { content: [{ type: "tool_use", id: toolCall.id, name: "mcp__custom-tools__echo", input: toolCall.arguments }] } },
	]);
	t.after(() => held.release());
	__testSetSdkQueryFactory(({ options }) => {
		queries.push(options);
		return queries.length === 1 ? held.query : answerWithConnectorStatus("replayed steer", sessionId, "connected");
	});
	setSessionConnectorScope(id, "required-google-calendar", [firstCalendarId]);
	const first = user("start query");
	const opening = terminal(start(id, [first]));
	await held.record.entered;
	assert.equal((await opening)?.reason, "toolUse");
	const replay = terminal(start(id, [
		first,
		{ role: "assistant", content: [toolCall], timestamp: Date.now() },
		{ role: "toolResult", toolCallId: toolCall.id, toolName: toolCall.name, content: [{ type: "text", text: "output" }], isError: false, timestamp: Date.now() },
		user("queued steer"),
	]));
	setSessionConnectorScope(id, "required-google-calendar", [secondCalendarId]);
	held.release([{ type: "result", subtype: "success", result: "initial done" }]);
	assert.equal((await replay)?.type, "done");
	assert.equal(queries.length, 2);
	assert.equal(queries[1].resume, sessionId);
	await assertCalendarSelection(queries[1], secondCalendarId, firstCalendarId);
	await assertCalendarSelection(queries[0], firstCalendarId, secondCalendarId);
});

for (const action of ["omit the list", "account-default", "session shutdown"]) {
	test(`calendar ID list clears when hosts ${action === "omit the list" ? action : `use ${action}`}`, async (t) => {
		const { root, queries, turn } = fixture(t, [gmail, calendar]);
		const id = "clear-calendar-list";
		setSessionConnectorScope(id, "required-google-calendar", [firstCalendarId]);
		assert.equal((await turn(id))?.type, "done");
		await assertCalendarSelection(queries[0], firstCalendarId, secondCalendarId);
		if (action === "session shutdown") {
			const handlers = new Map();
			claudeBridge({
				on: (event, handler) => handlers.set(event, [...(handlers.get(event) ?? []), handler]),
				events: { on: () => () => {}, emit() {} },
				registerProvider() {}, registerCommand() {},
			});
			t.after(() => setExtensionApi(undefined));
			const context = { sessionManager: { getSessionId: () => id, getEntries: () => [], getCwd: () => root }, ui: { notify() {} }, cwd: root };
			for (const handler of handlers.get("session_start")) await handler({ reason: "new" }, context);
			for (const handler of handlers.get("session_shutdown")) await handler({ reason: "quit" }, context);
		} else {
			setSessionConnectorScope(id, action === "account-default" ? action : "required-google-calendar");
		}
		assert.equal((await turn(id))?.type, "done");
		const options = queries.at(-1);
		assert.equal(options.env.ENABLE_CLAUDEAI_MCP_SERVERS, action === "omit the list" ? "0" : "1");
		assert.equal(await preToolUse(options, listCalendarEvents, { calendarId: secondCalendarId }), undefined);
	});
}
