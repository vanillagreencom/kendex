import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, readFileSync, writeFileSync, mkdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, dirname } from "node:path";
import { clearPackageConfigCache } from "../src/package-config.js";
import {
	connectorCachePath, connectorCacheScopeKey, readCachedConnectors, writeCachedConnectors,
	connectorMcpServers, connectorServersSnapshot, primeConnectorServers,
} from "../bundle/index.js";
import { waitFor } from "./lib/wait-for.mjs";

// The payload stores the FULL sha256 hex of the scope key (the filename keeps
// only the first 16 chars), never the raw CLAUDE_CONFIG_DIR path — a config-dir
// path is account-identifying and does not belong in a state file.
const scopeDigest = (scopeKey) => createHash("sha256").update(scopeKey).digest("hex");

// piUserDir() reads PI_CODING_AGENT_DIR, so each test gets its own state dir.
function withStateDir(fn) {
	const dir = mkdtempSync(join(tmpdir(), "conn-cache-"));
	const prev = process.env.PI_CODING_AGENT_DIR;
	process.env.PI_CODING_AGENT_DIR = dir;
	clearPackageConfigCache();
	try { return fn(dir); } finally {
		if (prev === undefined) delete process.env.PI_CODING_AGENT_DIR;
		else process.env.PI_CODING_AGENT_DIR = prev;
		clearPackageConfigCache();
		rmSync(dir, { recursive: true, force: true });
	}
}

const SLACK = { name: "Slack", installedServerId: "id-slack", installState: "connected" };

test("round-trips across processes: what one run writes, a cold run reads", () => {
	withStateDir(() => {
		assert.equal(writeCachedConnectors([SLACK], "/scope/a"), true);
		const read = readCachedConnectors("/scope/a");
		assert.deepEqual(read, [SLACK]);
		// And it must survive the same derivation the live path uses.
		assert.deepEqual(
			Object.keys(connectorMcpServers({ ok: true, complete: true, connectors: read })),
			["claude.ai Slack"],
		);
	});
});

test("scopes are isolated — one account never reads another's connectors", () => {
	// The org UUID is ignored by the inventory API; only the credential selects
	// the account. A shared cache entry would hand over the wrong account's list.
	withStateDir(() => {
		writeCachedConnectors([SLACK], "/scope/a");
		assert.equal(readCachedConnectors("/scope/b"), undefined);
		assert.notEqual(connectorCachePath("/scope/a"), connectorCachePath("/scope/b"));
	});
});

test("the raw scope path is never persisted — the payload stores its digest", () => {
	withStateDir(() => {
		assert.equal(writeCachedConnectors([SLACK], "/scope/secret-account-dir"), true);
		const raw = readFileSync(connectorCachePath("/scope/secret-account-dir"), "utf8");
		assert.equal(raw.includes("/scope/secret-account-dir"), false, "config-dir path must not be written to disk");
		assert.equal(JSON.parse(raw).scope, scopeDigest("/scope/secret-account-dir"));
	});
});

test("cache validity rejects stale or malformed files and accepts a fresh file", () => {
	const base = { version: 2, scope: scopeDigest("/scope/a"), connectors: [SLACK], savedAt: Date.now() };
	const rows = [
		["scope mismatch", JSON.stringify({ ...base, scope: scopeDigest("/scope/OTHER") }), undefined],
		["old version", JSON.stringify({ ...base, version: 1, scope: "/scope/a" }), undefined],
		["expired", JSON.stringify({ ...base, savedAt: Date.now() - 8 * 24 * 3600 * 1000 }), undefined],
		["future", JSON.stringify({ ...base, savedAt: Date.now() + 60_000 }), undefined],
		["wrong version", JSON.stringify({ ...base, version: 999 }), undefined],
		["corrupt", "{not json", undefined],
		["missing", undefined, undefined],
		["fresh", JSON.stringify({ ...base, savedAt: Date.now() - 6 * 24 * 3600 * 1000 }), [SLACK]],
	];
	for (const [name, raw, expected] of rows) {
		withStateDir(() => {
			const path = connectorCachePath("/scope/a");
			mkdirSync(dirname(path), { recursive: true });
			if (raw !== undefined) writeFileSync(path, raw);
			assert.deepEqual(readCachedConnectors("/scope/a"), expected, name);
		});
	}
});

test("malformed entries are not returned", () => {
	withStateDir(() => {
		writeCachedConnectors([{ nope: true }, SLACK], "/scope/b");
		assert.deepEqual(readCachedConnectors("/scope/b"), [SLACK], "unnamed entries are dropped");
	});
});

// drovr derives the filename on its own from this rule, so the expected names
// are literal: the first 16 hex of sha256("/scope/acct-one") and of
// sha256("<default>").
test("version-2 snapshot filename follows only the trimmed config directory", () => {
	const explicit = "6ad5323ebaaec197.json";
	const fallback = "b4c89bd2e70ca62d.json";
	for (const [configDir, secureDir, expectedKey, expectedFile] of [
		["/scope/acct-one", undefined, "/scope/acct-one", explicit],
		["/scope/acct-one", "/scope/acct-two", "/scope/acct-one", explicit],
		["/scope/acct-one", "", "/scope/acct-one", explicit],
		["  /scope/acct-one\t ", undefined, "/scope/acct-one", explicit],
		[undefined, undefined, "<default>", fallback],
		["", undefined, "<default>", fallback],
		["  ", "/scope/acct-two", "<default>", fallback],
	]) {
		const row = JSON.stringify(configDir);
		const key = connectorCacheScopeKey({ CLAUDE_CONFIG_DIR: configDir, CLAUDE_SECURESTORAGE_CONFIG_DIR: secureDir });
		assert.equal(key, expectedKey, row);
		assert.equal(connectorCachePath(key, "/pi"), join("/pi", "connector-cache", expectedFile), row);
	}
});

// A Pi host started with CLAUDE_SECURESTORAGE_CONFIG_DIR primes the store that
// variable names, with no CLAUDE_CONFIG_DIR, so its read has no version-2 key.
// A managed turn for a profile whose config directory is that same store
// shares the read and does have one. Each consumer has its own Pi directory so
// a write lands where its owner can be told apart.
function sharedReadWorld(t) {
	const root = mkdtempSync(join(tmpdir(), "conn-cache-shared-"));
	const store = join(root, "claude");
	mkdirSync(store);
	writeFileSync(join(store, ".credentials.json"), JSON.stringify({ claudeAiOauth: { accessToken: "shared-read" } }));
	writeFileSync(join(store, ".claude.json"), JSON.stringify({ oauthAccount: { organizationUuid: "shared-org" } }));
	const keys = ["CLAUDE_CONFIG_DIR", "CLAUDE_SECURESTORAGE_CONFIG_DIR", "PI_CODING_AGENT_DIR"];
	const previous = Object.fromEntries(keys.map((key) => [key, process.env[key]]));
	const setEnv = (values) => {
		for (const [key, value] of Object.entries(values)) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		clearPackageConfigCache();
	};
	const consumers = {
		startup: { eligible: false, piDir: join(root, "startup-pi"), env: { CLAUDE_CONFIG_DIR: undefined, CLAUDE_SECURESTORAGE_CONFIG_DIR: store } },
		// subscriberProfileEnv drops the inherited secure store and sets the
		// profile's config directory.
		managed: { eligible: true, piDir: join(root, "managed-pi"), env: { CLAUDE_CONFIG_DIR: store, CLAUDE_SECURESTORAGE_CONFIG_DIR: undefined } },
	};
	const as = (name, call) => {
		const { env, piDir } = consumers[name];
		setEnv({ ...env, PI_CODING_AGENT_DIR: piDir });
		return call();
	};
	const entered = Promise.withResolvers();
	const response = Promise.withResolvers();
	const fetch = t.mock.method(globalThis, "fetch", () => {
		entered.resolve();
		return response.promise;
	});
	t.after(() => {
		response.resolve(Response.json({ results: [] }));
		setEnv(previous);
		rmSync(root, { recursive: true, force: true });
	});
	const ready = (name) => as(name, () => Object.keys(connectorServersSnapshot()).length > 0);
	return { store, consumers, as, entered, response, fetch, ready };
}

test("each consumer of a shared inventory read saves only its own snapshot", async (t) => {
	for (const [label, starter, joiner, warm] of [
		["managed turn joins the startup read in flight", "startup", "managed", false],
		["managed turn takes the startup read's warm result", "startup", "managed", true],
		["startup prime joins the managed read in flight", "managed", "startup", false],
		["startup prime takes the managed read's warm result", "managed", "startup", true],
	]) {
		await t.test(label, async (t) => {
			const { store, consumers, as, entered, response, fetch, ready } = sharedReadWorld(t);

			as(starter, () => primeConnectorServers());
			await entered.promise;
			if (warm) {
				response.resolve(Response.json({ results: [SLACK] }));
				assert.equal(await waitFor(() => ready(starter)), true, "the starter's read completes");
			}
			as(joiner, () => connectorServersSnapshot());
			if (!warm) {
				response.resolve(Response.json({ results: [SLACK] }));
				assert.equal(await waitFor(() => ready(starter)), true, "the shared read completes");
			}

			assert.equal(fetch.mock.callCount(), 1, "both consumers share one inventory read");
			for (const [name, { eligible, piDir }] of Object.entries(consumers)) {
				const cacheDir = join(piDir, "connector-cache");
				if (eligible) {
					assert.deepEqual(readdirSync(cacheDir), [basename(connectorCachePath(store, piDir))], `${name} saves only its own key`);
					assert.deepEqual(readCachedConnectors(store, undefined, piDir), [SLACK], `${name} snapshot is readable cold`);
				} else {
					assert.equal(existsSync(cacheDir), false, `${name} saves no snapshot`);
				}
			}
		});
	}
});

// A long-running process holds its startup read in memory. Before its first
// managed turn, another process may save a later read for the profile, such as
// one taken after Slack was disconnected.
test("a warm write is stamped with its read's time and keeps a newer snapshot", async (t) => {
	for (const [label, newer] of [
		["no snapshot saved since the read", false],
		["a newer empty snapshot saved since the read", true],
	]) {
		await t.test(label, async (t) => {
			const { store, consumers, as, entered, response, ready } = sharedReadWorld(t);
			const { piDir } = consumers.managed;

			as("startup", () => primeConnectorServers());
			await entered.promise;
			response.resolve(Response.json({ results: [SLACK] }));
			assert.equal(await waitFor(() => ready("startup")), true, "the startup read completes");
			const readDone = Date.now();
			const turnAt = readDone + 60_000;
			t.mock.timers.enable({ apis: ["Date"], now: turnAt });
			try {
				if (newer) assert.equal(writeCachedConnectors([], store, undefined, piDir), true);
				as("managed", () => connectorServersSnapshot());
			} finally {
				t.mock.timers.reset();
			}

			const saved = JSON.parse(readFileSync(connectorCachePath(store, piDir), "utf8"));
			if (newer) {
				assert.deepEqual([saved.savedAt, saved.connectors], [turnAt, []], "the newer snapshot stays");
				assert.equal(readCachedConnectors(store, undefined, piDir), undefined, "a cold process declares nothing");
			} else {
				assert.ok(saved.savedAt <= readDone, "stamped no later than the read");
				assert.deepEqual(saved.connectors, [SLACK]);
			}
		});
	}
});
