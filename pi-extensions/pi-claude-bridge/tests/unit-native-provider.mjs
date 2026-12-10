/**
 * Tests for the native (pi >=0.81) provider construction — bridge 2.x's
 * replacement for the credential-gated register/unregister state machine.
 * The provider registers unconditionally; these tests pin that its auth
 * check/resolve report configured-ness truthfully (that is what makes pi hide
 * unconfigured claude-bridge models), that credential probes run at CALL time
 * (login/logout between calls is seen), and that both stream entry points are
 * the Claude Code subprocess router.
 * Uses the real modules — no API calls, no extension activation.
 */
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
	buildNativeProvider,
	claudeAuthSourceLabel,
	NATIVE_PROVIDER_UNSUPPORTED_MESSAGE,
	supportsNativeProvider,
} from "../src/native-provider.ts";
import * as piAi from "@earendil-works/pi-ai";
import { probeClaudeModels } from "../src/account-host.ts";
import { __testSetSdkQueryFactory } from "../src/sdk-query.ts";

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

it("refreshes the bridge catalog from Claude Code and Pi, retaining it on probe failure", async () => {
	const oldOpus = { ...MODELS[0], id: "claude-opus-4-5", contextWindow: 400_000, maxTokens: 8_000 };
	const liveOpus = {
		...oldOpus, id: "claude-opus-7-1", provider: "anthropic", reasoning: true,
		input: ["text", "image"], contextWindow: 900_000, maxTokens: 90_000,
	};
	const newId = "claude-opus-7-2";
	let catalog = [];
	let read = async () => [
		{ value: "default", resolvedModel: newId, displayName: "Default" },
		{ value: "opus", resolvedModel: newId, displayName: "New Opus", supportedEffortLevels: ["medium", "xhigh"] },
		{ value: "claude-haiku-special", displayName: "Special Haiku" },
	];
	const probeSignals = [];
	const cancellationClosed = Promise.withResolvers();
	let closed = 0;
	__testSetSdkQueryFactory(({ options }) => {
		probeSignals.push(options.abortController.signal);
		return { supportedModels: () => read(), close: () => { if (++closed === 4) cancellationClosed.resolve(); } };
	});
	try {
		const provider = buildNativeProvider(piAi, [...MODELS, oldOpus], () => {}, {}, () => true, {
			readCatalog: () => catalog,
			probe: (signal) => probeClaudeModels({ cwd: process.cwd(), env: {}, signal, deadlineMs: 500 }),
		});
		const models = piAi.createModels();
		models.setProvider(provider);
		await models.refresh({ allowNetwork: false });
		assert.equal(probeSignals.length, 0);
		catalog = [liveOpus];
		const result = await models.refresh();
		assert.equal(result.errors.size, 0);
		const refreshed = provider.getModels();
		assert.deepEqual(new Set(refreshed.map(({ id }) => id)), new Set([
			MODELS[0].id, oldOpus.id, liveOpus.id, newId, "claude-haiku-special",
		]));
		assert.equal(refreshed.length, 5);
		const discovered = refreshed.find(({ id }) => id === newId);
		assert.equal(discovered.name, "New Opus");
		assert.equal(discovered.contextWindow, 900_000);
		assert.equal(discovered.maxTokens, 90_000);
		assert.equal(discovered.reasoning, true);
		assert.deepEqual(discovered.input, ["text", "image"]);
		assert.deepEqual(discovered.thinkingLevelMap, { medium: "medium", xhigh: "xhigh" });
		assert.equal(discovered.provider, "pi-claude");
		assert.equal(discovered.api, "claude-bridge");

		for (const probeFailure of [
			async () => { throw new Error("SDK read refused"); },
			() => new Promise(() => {}),
		]) {
			read = probeFailure;
			const result = await models.refresh();
			assert.equal(result.errors.size, 0);
			assert.deepEqual(provider.getModels(), refreshed);
		}
		assert.deepEqual(probeSignals.map(({ aborted }) => aborted), [false, false, true]);
		assert.equal(closed, 3);

		const controller = new AbortController();
		read = () => {
			controller.abort();
			return new Promise(() => {});
		};
		assert.equal((await models.refresh({ signal: controller.signal })).aborted, true);
		await cancellationClosed.promise;
		assert.deepEqual(provider.getModels(), refreshed);
		assert.equal(probeSignals.at(-1).aborted, true);
		assert.equal(closed, 4);
	} finally {
		__testSetSdkQueryFactory();
	}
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
