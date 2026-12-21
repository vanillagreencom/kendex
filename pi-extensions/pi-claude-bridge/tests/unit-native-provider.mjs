/**
 * Tests for the native (pi >=0.81) provider construction — bridge 2.x's
 * replacement for the credential-gated register/unregister state machine.
 * The provider registers unconditionally; these tests pin that its auth
 * check/resolve report configured-ness truthfully (that is what makes pi hide
 * unconfigured claude-bridge models), that credential probes run at CALL time
 * (login/logout between calls is seen), and that both stream entry points are
 * the Claude Code subprocess router.
 * Uses the real modules with a fake SDK and Pi extension API for catalog discovery.
 */
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { InMemoryTransport } from "@modelcontextprotocol/sdk/inMemory.js";
import {
	buildNativeProvider,
	claudeAuthSourceLabel,
	NATIVE_PROVIDER_UNSUPPORTED_MESSAGE,
	supportsNativeProvider,
} from "../src/native-provider.ts";
import * as piAi from "@earendil-works/pi-ai";
import { createAgentSession, DefaultResourceLoader, SessionManager, SettingsManager } from "@earendil-works/pi-coding-agent";
import activateBridge, { CLAUDE_ACCOUNT_ROUTER_SYMBOL, STREAM_IDLE_TIMEOUT_ENV } from "../src/index.ts";
import { MODELS as BUNDLED_MODELS } from "../src/models.ts";
import { clearPackageConfigCache } from "../src/package-config.ts";
import { ctx } from "../src/query-state.ts";
import { __testSharedSessionLaneCount, getSharedSession, hasLiveLaneOwner, setExtensionApi, setSharedSession } from "../src/bridge-state.ts";
import { CONNECTOR_CALL_CUSTOM_TYPE, setConnectorCallAuditSink } from "../src/connector-audit.ts";
import { runInRequestLane } from "../src/request-lane.ts";
import { __testSetSdkQueryFactory } from "../src/sdk-query.ts";
import { answerSdkQuery, fakeSdkQuery, heldSdkQuery } from "./lib/fake-sdk-query.mjs";
import { piContext } from "./lib/transcript.mjs";
import { waitFor } from "./lib/wait-for.mjs";

// The darwin keychain fallback makes "no credentials" unobservable via env
// probes; production embedders and CI are linux, so pin the unconfigured-case
// assertions there.
const onDarwin = process.platform === "darwin";

async function withTempConfigDir(fn) {
	const dir = mkdtempSync(join(tmpdir(), "claude-bridge-native-test-"));
	try {
		return await fn(dir);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
}

const MODELS = [
	{ id: "claude-haiku-4-5", name: "Claude Haiku 4.5", reasoning: false, input: ["text"], contextWindow: 200000, maxTokens: 64000, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } },
];

// A pi-ai namespace carrying every export the probe requires, so a row can
// remove exactly one and nothing else.
const supportedHost = () => ({ createProvider() {}, getCurrentTools() {}, getCurrentSystemPrompt() {} });

function useTempSessionConfig(t, dir) {
	t.mock.method(process, "cwd", () => dir);
	const env = {
		PI_CODING_AGENT_DIR: dir,
		CLAUDE_CONFIG_DIR: dir,
		CLAUDE_CODE_OAUTH_TOKEN: "offline-test",
		CLAUDE_BRIDGE_ENABLE_CONNECTORS: "0",
		CLAUDE_BRIDGE_ISOLATED: "0",
		CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
	};
	const previous = Object.fromEntries(Object.keys(env).map((key) => [key, process.env[key]]));
	Object.assign(process.env, env);
	clearPackageConfigCache();
	t.after(() => {
		for (const [key, value] of Object.entries(previous)) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		clearPackageConfigCache();
	});
}

async function openPiSession(cwd, sessionManager = SessionManager.inMemory(cwd), modelRuntime) {
	const settingsManager = SettingsManager.inMemory();
	const resourceLoader = new DefaultResourceLoader({
		cwd, agentDir: cwd, settingsManager, extensionFactories: [activateBridge],
		noExtensions: true, noSkills: true, noThemes: true, noPromptTemplates: true, noContextFiles: true,
	});
	await resourceLoader.reload();
	const { session } = await createAgentSession({
		cwd, agentDir: cwd, settingsManager, resourceLoader, sessionManager, modelRuntime, noTools: true,
	});
	return session;
}

function connectorCall(toolUseId) {
	return {
		type: "assistant",
		message: { content: [{ type: "tool_use", id: toolUseId, name: "mcp__claude_ai_Gmail__list_messages", input: {} }] },
	};
}

const connectorEntries = (session) => session.sessionManager.getEntries().filter((entry) => entry.customType === CONNECTOR_CALL_CUSTOM_TYPE);

async function selectBridgeModel(session) {
	const model = session.modelRuntime.getModel("pi-claude", MODELS[0].id);
	assert.ok(model, "the runner exposes the bridge model");
	await session.setModel(model);
}

function registeredSession(id, cwd, modelsStore) {
	const handlers = new Map();
	const notifications = [];
	const models = piAi.createModels({ modelsStore });
	activateBridge({
		on: (event, handler) => handlers.set(event, [...(handlers.get(event) ?? []), handler]),
		events: { on: () => () => {}, emit() {} },
		registerProvider: (provider) => models.setProvider(provider),
		registerCommand() {},
	});
	const ctx = {
		cwd,
		modelRegistry: models,
		sessionManager: { getSessionId: () => id, getEntries: () => [], getCwd: () => cwd },
		ui: { notify: (...args) => notifications.push(args) },
		isProjectTrusted: () => true,
	};
	const emit = async (event, reason) => {
		for (const handler of handlers.get(event)) await handler({ reason }, ctx);
	};
	return {
		models, notifications,
		provider: models.getProvider("pi-claude"),
		start: () => emit("session_start", "startup"),
		stop: () => emit("session_shutdown", "quit"),
	};
}

it("shows the managed profile's user modelPicker entries missing from Pi", (t) => withTempConfigDir(async (cwd) => {
	useTempSessionConfig(t, cwd);
	const managed = join(cwd, "managed");
	mkdirSync(managed);
	mkdirSync(join(cwd, ".claude"));
	const picker = {
		options: [{ model: "claude-sonnet-7-8", label: "Pinned Sonnet", behavesAs: "claude-sonnet-4-6" }],
	};
	const forbiddenSettings = { apiKeyHelper: "inert-fixture", env: { ANTHROPIC_BASE_URL: "https://profile.invalid" } };
	writeFileSync(join(managed, "settings.json"), JSON.stringify({ modelPicker: picker, ...forbiddenSettings }));
	const checkoutPicker = { options: [{ model: "claude-opus-8-9", label: "Checkout model" }] };
	for (const file of ["settings.json", "settings.local.json"]) {
		writeFileSync(join(cwd, ".claude", file), JSON.stringify({ modelPicker: checkoutPicker }));
	}
	const writeSources = (settingSources) => {
		writeFileSync(join(cwd, "claude-bridge.json"), JSON.stringify({ provider: { settingSources } }));
		clearPackageConfigCache();
	};
	writeSources(["user", "project", "local"]);

	const profile = { profileId: "managed", label: "Managed", configDir: managed };
	const previousRouter = globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
	globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = { version: 1, current: () => profile };
	t.after(() => { globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = previousRouter; });
	let probeOptions;
	__testSetSdkQueryFactory(({ options }) => {
		probeOptions = options;
		return {
			// ModelInfo rows are the SDK boundary. Derive them from the settings
			// the actual probe sent so an omitted picker cannot pass this test.
			supportedModels: async () => (options.settings.modelPicker?.options ?? [])
				.map(({ model, label }) => ({ value: model, displayName: label })),
			close() {},
		};
	});
	t.after(() => __testSetSdkQueryFactory());
	const session = registeredSession("pinned-models", cwd);
	try {
		await session.start();
		assert.equal(session.models.getModel("pi-claude", picker.options[0].model), undefined);
		assert.equal((await session.models.refresh()).errors.size, 0);
		assert.equal(session.models.getModel("pi-claude", picker.options[0].model)?.name, picker.options[0].label);
		assert.deepEqual(probeOptions.settings.modelPicker, picker);
		assert.deepEqual(probeOptions.settingSources, []);
		assert.equal(probeOptions.settings.apiKeyHelper, undefined);
		assert.equal(probeOptions.env.ANTHROPIC_BASE_URL, undefined);
		assert.equal(probeOptions.env.CLAUDE_CODE_OAUTH_TOKEN, undefined);
		assert.equal(session.models.getModel("pi-claude", checkoutPicker.options[0].model), undefined);

		writeSources(["project", "local"]);
		// A profile can point to the checkout's .claude directory. The
		// admitted project file is still a project source in that case.
		profile.configDir = join(cwd, ".claude");
		assert.equal((await session.models.refresh()).errors.size, 0);
		assert.equal(probeOptions.settings.modelPicker, undefined);
		assert.equal(session.models.getModel("pi-claude", picker.options[0].model), undefined);
		assert.equal(session.models.getModel("pi-claude", checkoutPicker.options[0].model), undefined);
	} finally {
		await session.stop();
	}
}));

it("releases the bridge owner when the Pi SDK disposes its session", (t) => withTempConfigDir(async (cwd) => {
	useTempSessionConfig(t, cwd);
	await t.test("preserves the live runner and lane for the same transcript ID", async () => {
		const firstManager = SessionManager.inMemory(cwd);
		const secondManager = SessionManager.inMemory(cwd, {}, [firstManager.getHeader()]);
		const sessionId = firstManager.getSessionId();
		assert.equal(secondManager.getSessionId(), sessionId);
		const first = await openPiSession(cwd, firstManager);
		const second = await openPiSession(cwd, secondManager);
		try {
			const lane = { sessionId: "offline-child-session", cursor: 0, cwd };
			try {
				await first.bindExtensions({});
				await second.bindExtensions({});
				runInRequestLane(sessionId, () => setSharedSession(lane));
			} finally {
				first.dispose();
			}
			assert.equal(hasLiveLaneOwner(sessionId), true);
			assert.ok(globalThis[Symbol.for("claude-bridge:primaryInstance")]);
			assert.equal(runInRequestLane(sessionId, getSharedSession), lane);
		} finally {
			second.dispose();
		}
		assert.equal(hasLiveLaneOwner(sessionId), false);
		assert.equal(runInRequestLane(sessionId, getSharedSession), null);
		assert.equal(globalThis[Symbol.for("claude-bridge:primaryInstance")], undefined);
		assert.equal(globalThis[Symbol.for("claude-bridge:activeStreamSimple")], undefined);
	});
	for (const reuseId of [false, true]) {
		await t.test(`drops a disposed runner's late audit with ${reuseId ? "a reused transcript ID and shared runtime" : "a distinct transcript ID"}`, { timeout: 5000 }, async (t) => {
			const firstManager = SessionManager.inMemory(cwd);
			const secondManager = reuseId ? SessionManager.inMemory(cwd, {}, [firstManager.getHeader()]) : SessionManager.inMemory(cwd);
			assert.equal(firstManager.getSessionId() === secondManager.getSessionId(), reuseId);
			const survivor = await openPiSession(cwd, firstManager);
			const outgoing = await openPiSession(cwd, secondManager, reuseId ? survivor.modelRuntime : undefined);
			const child = heldSdkQuery([connectorCall("toolu_dispose")]);
			const audit = Promise.withResolvers();
			setConnectorCallAuditSink(audit.resolve);
			__testSetSdkQueryFactory(() => child.query);
			t.after(() => {
				setConnectorCallAuditSink(undefined);
				__testSetSdkQueryFactory();
			});
			try {
				let prompt;
				try {
					await survivor.bindExtensions({});
					await outgoing.bindExtensions({});
					await selectBridgeModel(outgoing);
					prompt = outgoing.prompt("Check the connector");
					await child.record.entered;
				} finally {
					outgoing.dispose();
					child.release([{ type: "result", subtype: "success", result: "done" }]);
				}
				await prompt;
				const { toolUseId, outcome } = await audit.promise;
				assert.deepEqual([toolUseId, outcome], ["toolu_dispose", "unobserved"]);
				assert.deepEqual(connectorEntries(outgoing), []);
				assert.deepEqual(connectorEntries(survivor), []);
			} finally {
				survivor.dispose();
			}
		});
	}
}));

for (const [setup, sharedRuntime, reuseId] of [
	["separate runtimes", false, false],
	["a shared runtime", true, false],
	["a shared runtime and reused transcript ID", true, true],
]) {
	it(`writes a surviving Pi SDK runner's audit and persistence with ${setup}`, (t) => withTempConfigDir(async (cwd) => {
		useTempSessionConfig(t, cwd);
		const lanesBefore = __testSharedSessionLaneCount();
		const survivor = await openPiSession(cwd);
		const manager = reuseId ? SessionManager.inMemory(cwd, {}, [survivor.sessionManager.getHeader()]) : SessionManager.inMemory(cwd);
		const outgoing = await openPiSession(cwd, manager, sharedRuntime ? survivor.modelRuntime : undefined);
		assert.equal(survivor.modelRuntime === outgoing.modelRuntime, sharedRuntime);
		assert.equal(survivor.sessionId === outgoing.sessionId, reuseId);
		let toolUseId;
		let childSessionId;
		__testSetSdkQueryFactory(() => fakeSdkQuery([
			{ type: "system", subtype: "init", session_id: childSessionId },
			connectorCall(toolUseId),
			{ type: "result", subtype: "success", result: "done" },
		]));
		t.after(() => __testSetSdkQueryFactory());
		const turns = new Map([[survivor, []], [outgoing, []]]);
		const markers = (session) => session.sessionManager.getEntries().filter((entry) => entry.customType === "claude-bridge-session");
		const assertTranscripts = () => {
			for (const [session, expected] of turns) {
				assert.deepEqual(connectorEntries(session).map((entry) => entry.data.toolUseId), expected.map((turn) => turn.toolUseId));
				assert.deepEqual(markers(session).map(({ data }) => [data.sessionId, data.piSessionId]), expected.map((turn) => [turn.childSessionId, session.sessionId]));
			}
		};
		const prompt = async (session, phase) => {
			toolUseId = `toolu_fresh_${phase}`;
			childSessionId = `offline-child-${phase}`;
			// Distinct opening prompts give reused-ID managers distinct conversations.
			await session.prompt(`Check the connector ${phase}`);
			// Pi's message_end schedules the marker for the next timer turn.
			await new Promise((resolve) => setTimeout(resolve, 0));
			turns.get(session).push({ toolUseId, childSessionId });
			assertTranscripts();
		};
		try {
			try {
				await survivor.bindExtensions({});
				await outgoing.bindExtensions({});
				await selectBridgeModel(survivor);
				if (sharedRuntime) {
					await selectBridgeModel(outgoing);
					await prompt(outgoing, "newer_before");
					await prompt(survivor, "older_before");
				}
				if (reuseId) await t.test("leaves a direct request with an ambiguous transcript ID out of both transcripts", { timeout: 5000 }, async () => {
					toolUseId = "toolu_direct";
					childSessionId = "offline-direct-child";
					const received = Promise.withResolvers();
					setConnectorCallAuditSink(received.resolve);
					try {
						const model = survivor.modelRuntime.getModel("pi-claude", MODELS[0].id);
						const messages = [{ role: "user", content: "Check the connector directly", timestamp: 0 }];
						const stream = survivor.modelRuntime.streamSimple(model, piContext({ messages }), { cwd, sessionId: survivor.sessionId });
						assert.equal((await stream.result()).stopReason, "stop");
						assert.equal((await received.promise).toolUseId, toolUseId);
						assertTranscripts();
					} finally {
						setConnectorCallAuditSink(undefined);
					}
				});
			} finally {
				outgoing.dispose();
			}
			await prompt(survivor, "older_after");
		} finally {
			survivor.dispose();
		}
		assert.equal(__testSharedSessionLaneCount(), lanesBefore, "disposed runners release their Claude session records");
	}));
}

for (const { name, steer, persistSession, rejects } of [
	{ name: "accepts the tool result when the callback omits persistence", rejects: false },
	{ name: "releases the SDK tool wait on a mixed-persistence steer", steer: true, rejects: true },
	{ name: "refuses an opted-out steer without launching another SDK query", steer: true, persistSession: false, rejects: true },
]) it(`starts an opted-out turn without Claude Code session persistence and ${name}`, { timeout: 5000 }, (t) => withTempConfigDir(async (cwd) => {
	useTempSessionConfig(t, cwd);
	const sessionId = "turn-without-persistence";
	const session = registeredSession(sessionId, cwd);
	const model = session.models.getModel("pi-claude", MODELS[0].id);
	const options = { cwd, sessionId };
	const abortController = new AbortController();
	const user = (content) => ({ role: "user", content, timestamp: 0 });
	const priorReply = { role: "assistant", content: [{ type: "text", text: "Earlier reply" }], timestamp: 0 };
	const messages = [user("Earlier request"), priorReply, user("Private request")];
	const tools = [{ name: "echo", description: "Echo", parameters: { type: "object", properties: {} } }];
	const child = heldSdkQuery([
		{ type: "system", subtype: "init", session_id: "offline-private-session" },
		{ type: "assistant", message: { content: [{ type: "tool_use", id: "private-echo", name: "mcp__custom-tools__echo", input: {} }] } },
	]);
	const launches = [];
	let server;
	__testSetSdkQueryFactory(({ prompt, options }) => {
		launches.push({ prompt, persistSession: options.persistSession, resume: options.resume });
		if (launches.length > 1) return answerSdkQuery("Extra query", "offline-extra");
		server = options.mcpServers["custom-tools"].instance;
		return child.query;
	});
	t.after(() => __testSetSdkQueryFactory());
	const client = new Client({ name: "bridge-persistence-test", version: "1" });
	try {
		await session.start();
		const first = await session.provider.streamSimple(model, piContext({ messages, tools }), {
			...options, persistSession: false, signal: abortController.signal,
		}).result();
		assert.equal(first.stopReason, "toolUse");
		await child.record.entered;
		assert.deepEqual(launches, [{ prompt: "Private request", persistSession: false, resume: undefined }]);
		assert.equal(existsSync(join(cwd, "projects")), false, "no import of existing messages to Claude Code");

		const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
		await server.connect(serverTransport);
		await client.connect(clientTransport);
		const mcpResult = client.callTool({ name: "echo", arguments: {} }, undefined, { timeout: 1000 });
		void mcpResult.then(
			() => child.release([{ type: "result", subtype: "success", result: "First answer" }]),
			() => child.release(),
		);
		const lane = runInRequestLane(sessionId, ctx);
		assert.equal(await waitFor(() => lane.pendingToolCalls.has("private-echo")), true);

		const toolResult = {
			role: "toolResult", toolCallId: "private-echo", toolName: "echo", timestamp: 1, isError: false,
			content: [{ type: "text", text: "Echo result" }],
		};
		const callbackContext = piContext({ messages: [...messages, first, toolResult, ...(steer ? [user("Private steer")] : [])], tools });
		const callback = session.provider.streamSimple(model, callbackContext, {
			...options, ...(persistSession === undefined ? {} : { persistSession }),
		});
		const [reply, received] = await Promise.all([callback.result(), mcpResult]);
		assert.equal(reply.stopReason, rejects ? "error" : "stop");
		assert.equal(received.isError === true, rejects);
		if (!rejects) assert.deepEqual(received.content, toolResult.content);
		assert.equal(child.record.interruptions, rejects ? 1 : 0);
		assert.equal(await waitFor(() => lane.activeQuery === null), true);
		assert.equal(lane.pendingToolCalls.size, 0);
		assert.equal(launches.length, 1);
		assert.equal(existsSync(join(cwd, "projects")), false);
		assert.equal(runInRequestLane(sessionId, getSharedSession), null, "the SDK's ephemeral id is never saved");
	} finally {
		abortController.abort();
		child.release();
		await client.close();
		await server?.close();
		await session.stop();
	}
}));

it("keeps the SDK persistence default on immediate successor turns", { timeout: 5000 }, (t) => withTempConfigDir(async (cwd) => {
	useTempSessionConfig(t, cwd);
	const sessionId = "turn-with-default-persistence";
	const session = registeredSession(sessionId, cwd);
	const model = session.models.getModel("pi-claude", MODELS[0].id);
	const options = { cwd, sessionId };
	const firstUser = { role: "user", content: "Owner request", timestamp: 0 };
	const launches = [];
	__testSetSdkQueryFactory(({ options }) => {
		launches.push({ hasPersistenceOption: Object.hasOwn(options, "persistSession"), resume: options.resume });
		return answerSdkQuery("Answer", launches.length === 2 ? "offline-private" : "offline-owner");
	});
	t.after(() => __testSetSdkQueryFactory());
	const prompt = (messages, streamOptions) => session.provider.streamSimple(model, piContext({ messages }), streamOptions).result();
	try {
		await session.start();
		const reply = await prompt([firstUser], options);
		assert.equal(reply.stopReason, "stop");
		const ownerRecord = runInRequestLane(sessionId, getSharedSession);
		assert.equal(ownerRecord.sessionId, "offline-owner");
		const privateReply = await prompt([{ role: "user", content: "Private request", timestamp: 1 }], { ...options, persistSession: false });
		assert.equal(privateReply.stopReason, "stop");
		assert.deepEqual(runInRequestLane(sessionId, getSharedSession), ownerRecord);
		const ownerReply = await prompt([firstUser, reply, { role: "user", content: "Owner follow-up", timestamp: 2 }], options);
		assert.equal(ownerReply.stopReason, "stop");
		assert.deepEqual(launches, [
			{ hasPersistenceOption: false, resume: undefined },
			{ hasPersistenceOption: true, resume: undefined },
			{ hasPersistenceOption: false, resume: "offline-owner" },
		]);
	} finally {
		await session.stop();
	}
}));

for (const failure of ["usage-limit", "stream-idle"]) {
	it(`starts a fresh opted-out turn immediately after a ${failure} error`, { timeout: 5000 }, (t) => withTempConfigDir(async (cwd) => {
		useTempSessionConfig(t, cwd);
		const sessionId = `failed-turn-${failure}`;
		const session = registeredSession(sessionId, cwd);
		const model = session.models.getModel("pi-claude", MODELS[0].id);
		const usageLimitMessage = "You've reached your session limit";
		const idleChild = failure === "stream-idle" ? heldSdkQuery() : undefined;
		const failedQuery = idleChild?.query ?? fakeSdkQuery([
			{ type: "result", subtype: "error_during_execution", errors: [usageLimitMessage] },
			new Error(usageLimitMessage),
		]);
		const close = t.mock.method(failedQuery, "close");
		const launches = [];
		__testSetSdkQueryFactory(({ prompt, options }) => {
			launches.push({ prompt, persistSession: options.persistSession, resume: options.resume, previousClosed: close.mock.callCount() > 0 });
			return launches.length === 1 ? failedQuery : answerSdkQuery("Fresh answer", "offline-successor");
		});
		t.after(() => __testSetSdkQueryFactory());
		const prompt = (content) => session.provider.streamSimple(model, piContext({ messages: [{ role: "user", content, timestamp: 0 }] }), {
			cwd, sessionId, persistSession: false,
		}).result();
		try {
			await session.start();
			if (idleChild) {
				const previous = process.env[STREAM_IDLE_TIMEOUT_ENV];
				process.env[STREAM_IDLE_TIMEOUT_ENV] = "1s";
				t.after(() => {
					if (previous === undefined) delete process.env[STREAM_IDLE_TIMEOUT_ENV];
					else process.env[STREAM_IDLE_TIMEOUT_ENV] = previous;
				});
				t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: Date.now() });
			}
			const failed = prompt("Private request that fails");
			if (idleChild) {
				await idleChild.record.entered;
				t.mock.timers.tick(1000);
			}
			const error = await failed;
			assert.equal(error.stopReason, "error");
			if (idleChild) assert.equal(error.rateLimitType, "stream_idle");
			else assert.equal(error.errorMessage, usageLimitMessage, "the provider forwards the CLI's usage-limit error");

			const successor = await prompt("Immediate private successor");
			assert.equal(successor.stopReason, "stop", successor.errorMessage);
			assert.deepEqual(launches, [
				{ prompt: "Private request that fails", persistSession: false, resume: undefined, previousClosed: false },
				{ prompt: "Immediate private successor", persistSession: false, resume: undefined, previousClosed: true },
			]);
		} finally {
			idleChild?.release();
			await session.stop();
		}
	}));
}

it("does not read the provider catalog during a tool-result continuation", (t) => withTempConfigDir(async (cwd) => {
	useTempSessionConfig(t, cwd);
	const sessionId = "tool-continuation";
	const session = registeredSession(sessionId, cwd);
	const model = session.models.getModel("pi-claude", MODELS[0].id);
	const catalogRead = t.mock.method(session.provider, "getModels");
	const user = { role: "user", content: "Echo this", timestamp: 0 };
	const tools = [{ name: "echo", description: "Echo", parameters: { type: "object", properties: {} } }];
	const toolCallId = "bridge-echo";
	const child = heldSdkQuery([
		{ type: "system", subtype: "init", session_id: "offline-tool-continuation" },
		{ type: "assistant", message: { content: [{ type: "tool_use", id: toolCallId, name: "mcp__custom-tools__echo", input: {} }] } },
	]);
	__testSetSdkQueryFactory(() => child.query);
	t.after(() => __testSetSdkQueryFactory());
	const abort = new AbortController();
	try {
		await session.start();
		catalogRead.mock.resetCalls();
		const options = { cwd, sessionId, signal: abort.signal };
		const first = await session.provider.streamSimple(model, piContext({ tools, messages: [user] }), options).result();
		assert.equal(first.stopReason, "toolUse");
		assert.equal(first.content[0].id, toolCallId);
		assert.equal(catalogRead.mock.callCount(), 1, "a fresh query reads the catalog");
		catalogRead.mock.resetCalls();
		const result = {
			role: "toolResult", toolCallId, toolName: "echo", timestamp: 1, isError: false,
			content: [{ type: "text", text: "Echo result" }],
		};
		const continued = session.provider.streamSimple(model, piContext({ tools, messages: [user, first, result] }), options);
		child.release([{ type: "result", subtype: "success", result: "continued" }]);
		assert.equal((await continued.result()).stopReason, "stop");
		assert.equal(catalogRead.mock.callCount(), 0);
	} finally {
		abort.abort();
		child.release();
		await session.stop();
	}
}));

it("refreshes the bridge catalog from Claude Code and Pi, retaining it on probe failure", async (t) => {
	const root = mkdtempSync(join(tmpdir(), "claude-bridge-catalog-"));
	t.after(() => rmSync(root, { recursive: true, force: true }));
	const agent = join(root, "agent");
	const executable = join(root, "claude");
	const parentCwd = join(root, "parent");
	const siblingCwd = join(root, "sibling");
	for (const path of [agent, parentCwd, siblingCwd]) mkdirSync(path);
	writeFileSync(executable, "#!/bin/sh\nexit 0\n");
	chmodSync(executable, 0o700);

	const ambient = join(root, "ambient-login");
	const managed = join(root, "managed-login");
	mkdirSync(managed);
	mkdirSync(join(parentCwd, ".claude"));
	writeFileSync(join(managed, "settings.json"), JSON.stringify({
		env: { ANTHROPIC_CUSTOM_MODEL_OPTION: "managed-model", ANTHROPIC_BASE_URL: "https://profile.invalid" },
		apiKeyHelper: "inert-fixture",
	}));
	writeFileSync(join(parentCwd, ".claude", "settings.json"), JSON.stringify({
		env: { ANTHROPIC_CUSTOM_MODEL_OPTION: "checkout-model" },
	}));
	const env = {
		PI_CODING_AGENT_DIR: agent,
		CLAUDE_BRIDGE_ISOLATED: "1",
		CLAUDE_BRIDGE_ENABLE_CONNECTORS: "0",
		CLAUDE_CODE_OAUTH_TOKEN: "ambient-token",
		CLAUDE_CONFIG_DIR: ambient,
		ANTHROPIC_BASE_URL: "https://ambient.invalid",
		ANTHROPIC_CUSTOM_MODEL_OPTION: "ambient-model",
		PATH: "",
		CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
	};
	const previous = Object.fromEntries(Object.keys(env).map((key) => [key, process.env[key]]));
	Object.assign(process.env, env);
	clearPackageConfigCache();
	t.after(() => {
		for (const [key, value] of Object.entries(previous)) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		clearPackageConfigCache();
		setExtensionApi(undefined);
	});
	const writeConfig = (provider) => {
		writeFileSync(join(agent, "claude-bridge.json"), JSON.stringify({ provider }));
		clearPackageConfigCache();
	};
	writeConfig({ pathToClaudeCodeExecutable: relative(process.cwd(), executable), settingSources: ["user", "project", "local"] });

	const route = { profileId: "managed", label: "Managed", configDir: managed };
	const selections = [];
	let routerAvailable = true;
	const previousRouter = globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
	globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = {
		version: 1,
		current(modelId, sessionId) {
			selections.push(["current", modelId, sessionId]);
			return sessionId === "parent" ? route : undefined;
		},
		acquire(input) {
			selections.push(["acquire", input]);
			if (!routerAvailable) throw new Error("No ready profile");
			return route;
		},
	};
	t.after(() => { globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = previousRouter; });

	const staleModel = { ...MODELS[0], id: "stale-model", provider: "pi-claude", api: "claude-bridge" };
	const stored = { checkedAt: Date.now(), models: [staleModel] };
	let storedOverlay = stored;
	const store = {
		async read(id) { return id === "pi-claude" ? storedOverlay : undefined; },
		async write(id, entry) { if (id === "pi-claude") storedOverlay = entry; },
		async delete(id) { if (id === "pi-claude") storedOverlay = undefined; },
	};
	const parent = registeredSession("parent", parentCwd, store);
	const sibling = registeredSession("sibling", siblingCwd, store);
	t.after(async () => { await sibling.stop(); await parent.stop(); });
	await parent.start();
	assert.equal(parent.models.getProvider("pi-claude"), parent.provider);

	const bundledOverlap = BUNDLED_MODELS.find(({ id }) => id.startsWith("claude-opus"));
	const liveFamily = {
		...MODELS[0], id: "claude-fable-7-1", reasoning: true,
		input: ["text", "image"], contextWindow: 900_000, maxTokens: 90_000,
		thinkingLevelMap: { off: null, high: "high" },
	};
	const siblingOnly = { ...liveFamily, id: "claude-fable-8-1" };
	const newId = "claude-fable-7-2";
	const newSonnet = "claude-sonnet-7-2";
	const newHaiku = "claude-haiku-7-2";
	const discoveredRows = [
		{ value: "default", resolvedModel: newId, displayName: "Default" },
		{ value: "fable", resolvedModel: newId, displayName: "New Fable", supportedEffortLevels: ["medium", "xhigh"] },
		{ value: "opus", resolvedModel: bundledOverlap.id, displayName: bundledOverlap.name },
		{ value: "claude-fable-7-3", displayName: "Other Fable" },
		{ value: "sonnet", resolvedModel: newSonnet, displayName: "New Sonnet", supportedEffortLevels: ["low", "high"] },
		{ value: "haiku", resolvedModel: newHaiku, displayName: "New Haiku", supportedEffortLevels: ["medium", "max"] },
	];
	let answer = Promise.withResolvers();
	let started = Promise.withResolvers();
	let closed = Promise.withResolvers();
	let probes = 0;
	let readPrompt;
	__testSetSdkQueryFactory(({ prompt, options }) => {
		probes += 1;
		readPrompt = prompt;
		started.resolve(options);
		return { supportedModels: () => answer.promise, close: () => closed.resolve() };
	});
	t.after(() => __testSetSdkQueryFactory());
	const refresh = (session, signal) => {
		answer = Promise.withResolvers();
		started = Promise.withResolvers();
		closed = Promise.withResolvers();
		return session.models.refresh({ signal });
	};
	const setLiveCatalog = (session, entries) => session.models.setProvider(piAi.createProvider({
		id: "anthropic",
		api: { stream() {}, streamSimple() {} },
		models: entries.map((model) => ({ ...model, provider: "anthropic", api: "anthropic-messages" })),
	}));
	await parent.models.refresh({ allowNetwork: false });
	assert.equal(probes, 0);
	assert.equal(parent.provider.accountModelCheck, "skipped");
	assert.equal(parent.models.getModel("pi-claude", staleModel.id), undefined);
	assert.equal(parent.models.getModel("pi-claude", bundledOverlap.id).offeredByAccount, undefined);
	setLiveCatalog(parent, [liveFamily, { ...bundledOverlap, contextWindow: 310_000 }]);
	let pending = refresh(parent);
	const options = await started.promise;
	assert.equal(options.cwd, parentCwd);
	assert.equal(options.pathToClaudeCodeExecutable, executable);
	assert.equal(options.env.CLAUDE_CONFIG_DIR, managed);
	assert.equal(options.env.CLAUDE_CODE_OAUTH_TOKEN, undefined);
	assert.equal(options.env.ANTHROPIC_BASE_URL, undefined);
	assert.equal(options.env.ANTHROPIC_CUSTOM_MODEL_OPTION, "managed-model");
	assert.deepEqual(selections, [["current", "default", "parent"]]);
	assert.deepEqual(options.settingSources, []);
	assert.equal(options.settings.apiKeyHelper, undefined);
	assert.equal(options.settings.disableAllHooks, true);
	assert.equal(options.settings.env.ENABLE_CLAUDEAI_MCP_SERVERS, "0");
	assert.equal(options.strictMcpConfig, true);
	assert.equal(options.persistSession, false);
	assert.deepEqual(options.tools, []);
	assert.equal((await readPrompt.next()).done, true);

	await sibling.start();
	assert.equal(sibling.models.getProvider("pi-claude"), sibling.provider);
	assert.notEqual(parent.provider, sibling.provider);
	setLiveCatalog(sibling, [siblingOnly]);
	answer.resolve(discoveredRows);
	assert.equal((await pending).errors.size, 0);
	await closed.promise;

	assert.equal(parent.provider.accountModelCheck, "succeeded");
	const refreshed = parent.provider.getModels();
	assert.deepEqual(new Set(refreshed.map(({ id }) => id)), new Set([
		...BUNDLED_MODELS.map(({ id }) => id), liveFamily.id, newId, newSonnet, newHaiku, "claude-fable-7-3",
	]));
	assert.equal(refreshed.length, new Set(refreshed.map(({ id }) => id)).size);
	assert.equal(parent.models.getModel("pi-claude", bundledOverlap.id).contextWindow, 310_000);
	assert.equal(parent.models.getModel("pi-claude", bundledOverlap.id).offeredByAccount, true);
	assert.equal(parent.models.getModel("pi-claude", MODELS[0].id).offeredByAccount, false);
	const discovered = parent.models.getModel("pi-claude", newId);
	assert.equal(discovered.offeredByAccount, true);
	assert.equal(discovered.name, "New Fable");
	assert.equal(discovered.contextWindow, 900_000);
	assert.equal(discovered.maxTokens, 90_000);
	assert.equal(discovered.reasoning, true);
	assert.deepEqual(discovered.input, ["text", "image"]);
	assert.deepEqual(piAi.getSupportedThinkingLevels(discovered), ["medium", "xhigh"]);
	assert.deepEqual(piAi.getSupportedThinkingLevels(parent.models.getModel("pi-claude", newSonnet)), ["low", "high"]);
	assert.deepEqual(piAi.getSupportedThinkingLevels(parent.models.getModel("pi-claude", newHaiku)), ["medium", "max"]);
	const directModel = parent.models.getModel("pi-claude", "claude-fable-7-3");
	assert.deepEqual(directModel.thinkingLevelMap, liveFamily.thinkingLevelMap);
	assert.equal(directModel.offeredByAccount, true);
	assert.equal(discovered.provider, "pi-claude");
	assert.equal(discovered.api, "claude-bridge");

	// PATH entries and configured paths both resolve before moving to child cwd.
	writeConfig({ settingSources: [] });
	delete process.env.CLAUDE_BRIDGE_ISOLATED;
	process.env.PATH = relative(process.cwd(), dirname(executable));
	pending = refresh(sibling);
	const siblingOptions = await started.promise;
	assert.equal(siblingOptions.cwd, siblingCwd);
	assert.equal(siblingOptions.pathToClaudeCodeExecutable, executable);
	assert.equal(siblingOptions.env.CLAUDE_CONFIG_DIR, managed);
	assert.equal(siblingOptions.env.ANTHROPIC_CUSTOM_MODEL_OPTION, "ambient-model");
	assert.deepEqual(siblingOptions.settingSources, []);
	assert.deepEqual(selections.slice(-2), [["current", "default", "sibling"], ["acquire", { modelId: "default" }]]);
	answer.resolve([]);
	assert.equal((await pending).errors.size, 0);
	assert.equal(sibling.models.getModel("pi-claude", siblingOnly.id).contextWindow, 900_000);
	assert.equal(sibling.models.getModel("pi-claude", bundledOverlap.id).offeredByAccount, false);
	assert.equal(sibling.models.getModel("pi-claude", liveFamily.id), undefined);
	await parent.models.refresh({ allowNetwork: false });
	assert.equal(parent.provider.accountModelCheck, "skipped");
	assert.deepEqual(parent.provider.getModels(), refreshed);
	assert.deepEqual(storedOverlay, stored);

	routerAvailable = false;
	const probesBeforeRefusal = probes;
	assert.equal((await refresh(sibling)).errors.size, 0);
	assert.equal(probes, probesBeforeRefusal);
	assert.equal(sibling.models.getModel("pi-claude", siblingOnly.id).contextWindow, 900_000);
	routerAvailable = true;

	pending = refresh(sibling);
	const ending = await started.promise;
	await sibling.stop();
	assert.equal((await pending).errors.size, 0);
	await closed.promise;
	assert.equal(ending.abortController.signal.aborted, true);
	assert.equal(sibling.models.getModel("pi-claude", siblingOnly.id).contextWindow, 900_000);

	pending = refresh(parent);
	assert.equal((await started.promise).cwd, parentCwd);
	answer.resolve(discoveredRows);
	assert.equal((await pending).errors.size, 0);
	assert.equal(parent.provider.accountModelCheck, "succeeded");
	assert.deepEqual(parent.provider.getModels(), refreshed);

	pending = refresh(parent);
	await started.promise;
	answer.reject(new Error("SDK read refused"));
	assert.equal((await pending).errors.size, 0);
	await closed.promise;
	assert.equal(parent.provider.accountModelCheck, "failed");
	assert.deepEqual(parent.provider.getModels(), refreshed);

	t.mock.timers.enable({ apis: ["setTimeout"] });
	pending = refresh(parent);
	const timedOut = await started.promise;
	t.mock.timers.tick(3_000);
	assert.equal((await pending).errors.size, 0);
	await closed.promise;
	assert.equal(timedOut.abortController.signal.aborted, true);
	assert.deepEqual(parent.provider.getModels(), refreshed);

	const controller = new AbortController();
	const reason = new Error("picker closed");
	pending = refresh(parent, controller.signal);
	const cancelled = await started.promise;
	controller.abort(reason);
	assert.equal((await pending).aborted, true);
	// The clock stays fixed, so the probe deadline cannot close this query.
	assert.equal(cancelled.abortController.signal.reason, reason);
	await closed.promise;
	assert.deepEqual(parent.provider.getModels(), refreshed);
	delete globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
	process.env.CLAUDE_BRIDGE_ISOLATED = "1";
	writeConfig({ pathToClaudeCodeExecutable: relative(process.cwd(), executable), settingSources: ["user", "project", "local"] });
	pending = refresh(parent);
	const direct = await started.promise;
	assert.equal(direct.env.CLAUDE_CONFIG_DIR, ambient);
	assert.equal(direct.env.CLAUDE_CODE_OAUTH_TOKEN, env.CLAUDE_CODE_OAUTH_TOKEN);
	assert.equal(direct.env.ANTHROPIC_BASE_URL, env.ANTHROPIC_BASE_URL);
	assert.deepEqual(direct.settingSources, ["user"]);
	answer.resolve(discoveredRows);
	assert.equal((await pending).errors.size, 0);

	let oneShotOptions;
	__testSetSdkQueryFactory(({ options }) => {
		oneShotOptions = options;
		return fakeSdkQuery([{ type: "result", subtype: "success", result: "summary" }]);
	});
	const oneShot = parent.provider.streamSimple(discovered, piContext({
		messages: [{ role: "user", content: "Summarize this", timestamp: 0 }],
	}), { cwd: parentCwd, cacheRetention: "none", sessionId: "parent" });
	const events = [];
	for await (const event of oneShot) events.push(event);
	assert.equal(events.at(-1)?.type, "done");
	assert.equal(oneShotOptions.model, newId);
	assert.deepEqual(parent.notifications, []);
	assert.deepEqual(sibling.notifications, []);
});

describe("supportsNativeProvider", () => {
	it("detects the installed pi-ai as supported", () => {
		assert.equal(supportsNativeProvider(piAi), true);
	});

	it("rejects a host missing any export the bridge reads off the namespace", () => {
		// Each of these is read through the namespace rather than named-imported,
		// because a named import of a missing export fails module linking and takes
		// the whole extension down before this probe can report anything.
		for (const name of ["createProvider", "getCurrentTools", "getCurrentSystemPrompt"]) {
			const host = supportedHost();
			delete host[name];
			assert.equal(supportsNativeProvider(host), false, `missing ${name}`);
			assert.equal(supportsNativeProvider({ ...supportedHost(), [name]: "nope" }), false, `${name} not callable`);
		}
		assert.equal(supportsNativeProvider(supportedHost()), true, "the control host is otherwise accepted");
	});

	it("rejects a host that is not a namespace at all", () => {
		for (const host of [{}, undefined]) {
			assert.equal(supportsNativeProvider(host), false, JSON.stringify(host) ?? "undefined");
		}
	});
});

describe("NATIVE_PROVIDER_UNSUPPORTED_MESSAGE", () => {
	it("names the pi floor a reader has to act on", () => {
		assert.match(NATIVE_PROVIDER_UNSUPPORTED_MESSAGE, /pi >= 0\.86/);
	});
});

describe("claudeAuthSourceLabel", () => {
	it("names the env token that will authenticate, else the login default", () => {
		for (const [env, expected] of [
			[{ CLAUDE_CODE_OAUTH_TOKEN: "tok" }, "CLAUDE_CODE_OAUTH_TOKEN"],
			[{ ANTHROPIC_API_KEY: "key" }, "ANTHROPIC_API_KEY"],
			[{}, "Claude Code login"],
		]) {
			assert.equal(claudeAuthSourceLabel(env), expected, JSON.stringify(env));
		}
	});
});

describe("buildNativeProvider", () => {
	it("rejects a host without the native provider API", () => {
		assert.throws(() => buildNativeProvider({}, MODELS, () => {}), { code: "CLAUDE_BRIDGE_NATIVE_PROVIDER_UNSUPPORTED" });
	});

	it("builds a provider whose id, models, and stamped fields match the bridge contract", () => {
		const provider = buildNativeProvider(piAi, MODELS, () => {}, {});
		assert.equal(provider.id, "pi-claude");
		const models = provider.getModels();
		assert.equal(models.length, 1);
		assert.equal(models[0].id, "claude-haiku-4-5");
		// The legacy config path stamped these during composition; the native
		// path must stamp them itself or downstream provider routing breaks.
		assert.equal(models[0].provider, "pi-claude");
		assert.equal(models[0].api, "claude-bridge");
	});

	it("re-homes source models under pi-claude even when they carry a provider field", () => {
		const provider = buildNativeProvider(piAi, [{ ...MODELS[0], provider: "anthropic" }], () => {}, {});
		assert.equal(provider.getModels()[0].provider, "pi-claude");
		assert.equal(provider.getModels()[0].api, "claude-bridge");
	});

	it("accepts a dynamic companion account-pool credential probe", async () => {
		let available = false;
		const provider = buildNativeProvider(piAi, MODELS, () => {}, {}, () => available);
		assert.equal(await provider.auth.apiKey.check({ ctx: {} }), undefined);
		available = true;
		assert.deepEqual(
			await provider.auth.apiKey.check({ ctx: {} }),
			{ type: "api_key", source: "Claude Code login" },
		);
		assert.equal((await provider.auth.apiKey.resolve({ ctx: {} })).auth.apiKey, "not-used");
	});

	it("reports unconfigured when no credential signal exists", { skip: onDarwin }, () => withTempConfigDir(async (dir) => {
		const provider = buildNativeProvider(piAi, MODELS, () => {}, { CLAUDE_CONFIG_DIR: dir });
		assert.equal(await provider.auth.apiKey.check({ ctx: {} }), undefined);
		assert.equal(await provider.auth.apiKey.resolve({ ctx: {} }), undefined);
	}));

	it("reports configured with a source label when credentials exist", () => withTempConfigDir(async (dir) => {
		writeFileSync(join(dir, ".credentials.json"), "{}");
		const provider = buildNativeProvider(piAi, MODELS, () => {}, { CLAUDE_CONFIG_DIR: dir });
		const check = await provider.auth.apiKey.check({ ctx: {} });
		assert.deepEqual(check, { type: "api_key", source: "Claude Code login" });
		const resolved = await provider.auth.apiKey.resolve({ ctx: {} });
		assert.equal(resolved.auth.apiKey, "not-used");
		assert.equal(resolved.source, "Claude Code login");
	}));

	it("re-probes credentials at call time — login and logout between calls are seen", { skip: onDarwin }, () => withTempConfigDir(async (dir) => {
		const provider = buildNativeProvider(piAi, MODELS, () => {}, { CLAUDE_CONFIG_DIR: dir });
		assert.equal(await provider.auth.apiKey.check({ ctx: {} }), undefined, "starts unconfigured");
		writeFileSync(join(dir, ".credentials.json"), "{}");
		assert.notEqual(await provider.auth.apiKey.check({ ctx: {} }), undefined, "login is seen without rebuilding the provider");
		rmSync(join(dir, ".credentials.json"));
		assert.equal(await provider.auth.apiKey.check({ ctx: {} }), undefined, "logout is seen without rebuilding the provider");
	}));

	it("routes BOTH stream entry points through the given streamSimple (subscription billing path)", () => {
		const calls = [];
		const streamSimple = (...args) => { calls.push(args); return "stream-result"; };
		const provider = buildNativeProvider(piAi, MODELS, streamSimple, {});
		const model = provider.getModels()[0];
		assert.equal(provider.streamSimple(model, { messages: [] }, {}), "stream-result");
		assert.equal(provider.stream(model, { messages: [] }, {}), "stream-result");
		assert.equal(calls.length, 2);
	});
});
