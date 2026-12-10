// Connector prime/snapshot host: the per-credential-scope inventory cache the
// account-default query path reads synchronously. Extracted from index.ts —
// this is process-lifetime runtime state, not provider streaming logic.
//
// Connector declarations for the query path, cached per credential scope. The
// inventory is one HTTPS round trip; account-default turns do not wait for it.
// Two accounts on one host differ by which credential directory was read:
// the org UUID in the request path does not select the account.
//
import { readFileSync as nodeReadFileSync } from "node:fs";
import { subscriberProfileEnv } from "./account-router.js";
import { preflightClaudeExecutable, resolveClaudeExecutable, spawnClaudeCodeWithDiagnostics } from "./claude-executable.js";
import { connectorCacheScopeKey, readCachedConnectors, writeCachedConnectors } from "./connector-cache.js";
import { connectorServerName, listAccountConnectors, resolveClaudeOAuth, type ConnectorInventory } from "./connector-inventory.js";
import { CLAUDE_BRIDGE_TOOL_ISOLATION, connectorDeclarationsDisabled, connectorMcpDeclarations, connectorMcpServers, denyAllToolsHook } from "./connectors.js";
import { debug } from "./debug.js";
import { piUserDir } from "./package-config.js";
import { sdkQueryFactory } from "./sdk-query.js";

export type SessionConnectorScope = "account-default" | "none" | "required-google-calendar";
type ScopedConnectors = Exclude<SessionConnectorScope, "account-default">;

const SESSION_CONNECTOR_SCOPES = Symbol.for("kendex.pi.claude-bridge.connector-scopes.v1");
// Bound registrations from embedding hosts that never emit Pi shutdown.
// Reject a new registration rather than evict a live session to account default.
const MAX_SCOPED_SESSIONS = 1024;
const host = globalThis as Record<symbol, unknown>;
const sessionScopes = (host[SESSION_CONNECTOR_SCOPES] ??= new Map<string, ScopedConnectors>()) as Map<string, ScopedConnectors>;

export function setSessionConnectorScope(sessionId: string, scope: SessionConnectorScope): void {
	if (typeof sessionId !== "string") throw new TypeError("A connector scope needs a Pi session ID.");
	switch (scope) {
		case "account-default":
			sessionScopes.delete(sessionId);
			return;
		case "none":
		case "required-google-calendar":
			if (sessionScopes.size >= MAX_SCOPED_SESSIONS && !sessionScopes.has(sessionId)) {
				throw new Error("Cannot scope another Pi session: release an existing connector scope first.");
			}
			sessionScopes.set(sessionId, scope);
			return;
		default: {
			const unexpected: never = scope;
			throw new TypeError(`Unknown Pi session connector scope: ${unexpected}`);
		}
	}
}

export function sessionConnectorScope(sessionId: string | undefined): SessionConnectorScope {
	return (sessionId === undefined ? undefined : sessionScopes.get(sessionId)) ?? "account-default";
}

const requiredConnectorMessages = {
	disabled: "Account connectors are off. Enable them and retry.",
	declarations: "Connector declarations are off. Turn them on and retry.",
	authentication: "Claude is not connected. Sign in to Claude and retry.",
	credentials: "The bridge could not read the connector list. Retry the turn.",
	inventory: "The connector list is unavailable. Retry the turn.",
	calendar: "Google Calendar is not available. Check its connection and retry.",
} as const;

export class RequiredConnectorUnavailable extends Error {
	readonly code: "required_connector_unavailable" | "required_connector_authentication_failed";

	constructor(cause: keyof typeof requiredConnectorMessages) {
		super(requiredConnectorMessages[cause]);
		this.code = cause === "authentication" ? "required_connector_authentication_failed" : "required_connector_unavailable";
		debug(`${this.code}: ${cause}`);
	}
}

type ConnectorServers = Record<string, unknown>;
export type ConnectorQueryScope = {
	enableCloudMcp: boolean;
	nativeCloudDiscovery: boolean;
	connectorServers: ConnectorServers;
	requiredServer?: string;
};

export function accountDefaultConnectorQueryScope(enabled: boolean, claudeConfigDir?: string): ConnectorQueryScope {
	return accountDefaultScopeForSource(enabled, captureConnectorInventorySource(claudeConfigDir));
}

function accountDefaultScopeForSource(enabled: boolean, source: ConnectorInventorySource): ConnectorQueryScope {
	return {
		enableCloudMcp: enabled,
		nativeCloudDiscovery: enabled,
		connectorServers: enabled ? snapshotForSource(source) : {},
	};
}

function requiredConnectorRefusal(enabled: boolean): "disabled" | "declarations" | undefined {
	if (!enabled) return "disabled";
	if (connectorDeclarationsDisabled()) return "declarations";
	return undefined;
}

// This check only avoids an unnecessary network request. It does not authorize
// a child; the caller must resolve its scope synchronously after any wait.
export function prepareConnectorInventory(
	scope: SessionConnectorScope,
	connectorsEnabled: () => boolean,
	source: ConnectorInventorySource,
	refreshCredentials: () => Promise<void>,
): Promise<ConnectorInventoryRead> | undefined {
	if (scope === "required-google-calendar" && requiredConnectorRefusal(connectorsEnabled()) === undefined) {
		return loadConnectorServers(source, {}, refreshCredentials);
	}
	return undefined;
}

export function resolveConnectorQueryScope(
	scope: SessionConnectorScope,
	enabled: boolean,
	source: ConnectorInventorySource,
	inventory?: ConnectorInventoryRead,
): ConnectorQueryScope {
	switch (scope) {
		case "account-default":
			return accountDefaultScopeForSource(enabled, source);
		case "none":
			return { enableCloudMcp: false, nativeCloudDiscovery: false, connectorServers: {} };
		case "required-google-calendar": {
			const refusal = requiredConnectorRefusal(enabled);
			if (refusal !== undefined) throw new RequiredConnectorUnavailable(refusal);
			if (inventory === undefined) throw new RequiredConnectorUnavailable("inventory");
			if (inventory.ok === false) throw new RequiredConnectorUnavailable(inventory.cause);
			const name = connectorServerName("Google Calendar");
			const calendar = connectorMcpDeclarations(inventory.connectors)[name];
			if (!calendar) throw new RequiredConnectorUnavailable("calendar");
			return {
				enableCloudMcp: true, nativeCloudDiscovery: false, connectorServers: { [name]: calendar }, requiredServer: name,
			};
		}
		default: {
			const unexpected: never = scope;
			throw new TypeError(`Unknown Pi session connector scope: ${unexpected}`);
		}
	}
}

// Read a credential file, treating any read error as "absent" — a missing or
// unreadable candidate must fall through to the next one, not abort resolution.
export function readCredentialFile(path: string): string | undefined {
	try {
		return nodeReadFileSync(path, "utf8");
	} catch {
		return undefined;
	}
}

type CompleteInventory = Extract<ConnectorInventory, { ok: true }>;
export type ConnectorInventoryRead = CompleteInventory | { ok: false; cause: "authentication" | "credentials" | "inventory" };
type PendingConnectorInventory = {
	result: Promise<ConnectorInventoryRead>;
	piDirs: Set<string>;
	refreshCredentials?: () => Promise<void>;
};
const connectorServerCache = new Map<string, CompleteInventory>();
const connectorServerPending = new Map<string, PendingConnectorInventory>();
// Epoch ms of the last FAILED inventory attempt per scope, so a persistently
// failing account cools down instead of issuing one HTTPS request per turn
//  Missing credentials are exempt: that check is a local file read
// with no request to bound, and a just-completed `claude login` must take
// effect on the next turn.
const connectorServerFailureAt = new Map<string, number>();

// Deadline on the inventory round trip. Without one, a hung claude.ai request
// held the pending flag forever — same budget as the account-host probe's
// ACCOUNT_PROBE_DEADLINE_MS.
const CONNECTOR_PRIME_TIMEOUT_MS = 10_000;
const CONNECTOR_PRIME_FAILURE_COOLDOWN_MS = 60_000;

export async function refreshConnectorCredentials(cwd: string, childEnv: NodeJS.ProcessEnv, configuredExecutable?: string): Promise<void> {
	const claudeExecutable = resolveClaudeExecutable(configuredExecutable);
	if (claudeExecutable) preflightClaudeExecutable(claudeExecutable, cwd);
	const abortController = new AbortController();
	const env = subscriberProfileEnv({ configDir: childEnv.CLAUDE_CONFIG_DIR }, { ...childEnv, CLAUDE_CODE_OAUTH_TOKEN: undefined });
	// The CLI's built-in /usage command renewed and saved an expired token in a
	// loopback probe of the bundled SDK (0.3.323). The inventory reader never
	// uses the refresh token or writes credentials itself.
	const query = sdkQueryFactory({
		prompt: "/usage",
		options: {
			cwd, abortController, persistSession: false, strictMcpConfig: true, settingSources: [],
			...CLAUDE_BRIDGE_TOOL_ISOLATION,
			hooks: { PreToolUse: [{ hooks: [denyAllToolsHook()] }] },
			env: { ...env, ENABLE_CLAUDEAI_MCP_SERVERS: "0", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1" },
			...(claudeExecutable ? { pathToClaudeCodeExecutable: claudeExecutable } : {}),
			spawnClaudeCodeProcess: spawnClaudeCodeWithDiagnostics,
		},
	});
	let timer: ReturnType<typeof setTimeout> | undefined;
	const deadline = new Promise<void>((resolve) => {
		timer = setTimeout(resolve, CONNECTOR_PRIME_TIMEOUT_MS);
		timer.unref?.();
	});
	try {
		// The credential write may follow the result message. Wait for the child
		// to finish before the caller rereads the file.
		const consume = async () => { for await (const _ of query) { /* drain the local command */ } };
		await Promise.race([consume(), deadline]);
	} finally {
		clearTimeout(timer);
		abortController.abort();
		query.close();
	}
}

/** Overrides for tests; production callers use the defaults. */
export type PrimeConnectorOverrides = {
	timeoutMs?: number;
	failureCooldownMs?: number;
	now?: () => number;
};

function connectorMemoryKey(env: NodeJS.ProcessEnv): string {
	// Disk keeps its published default key; a pending live read may only
	// be shared by children that probe the same credential paths.
	return JSON.stringify([connectorCacheScopeKey(env), env.CLAUDE_CONFIG_DIR === undefined ? env.HOME?.trim() : undefined]);
}

// Credential resolution env for a selected scope: managed requests always pass
// their RESOLVED dir (accountSessionScope), so the parent's CLAUDE_CONFIG_DIR
// never leaks into another profile's lookup; legacy passes undefined and keeps
// the process-env rule.
export function connectorCredentialEnv(claudeConfigDir?: string, base: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv {
	return {
		CLAUDE_CONFIG_DIR: (claudeConfigDir ?? base.CLAUDE_CONFIG_DIR)?.trim() || undefined,
		HOME: base.HOME,
	};
}

type ConnectorInventorySource = {
	env: NodeJS.ProcessEnv;
	piDir: string;
};

export function captureConnectorInventorySource(claudeConfigDir?: string, base?: NodeJS.ProcessEnv): ConnectorInventorySource {
	return { env: connectorCredentialEnv(claudeConfigDir, base), piDir: piUserDir() };
}

// Account-default callers prime on registration and read a synchronous
// snapshot. Only an explicit required-connector query waits for live results
// and bypasses the background prime's cooldown.
export function primeConnectorServers(claudeConfigDir?: string, overrides: PrimeConnectorOverrides = {}): void {
	primeForSource(captureConnectorInventorySource(claudeConfigDir), overrides);
}

function primeForSource(source: ConnectorInventorySource, overrides: PrimeConnectorOverrides = {}): void {
	const key = connectorMemoryKey(source.env);
	if (joinPendingConnectorRead(key, source.piDir) || connectorServerCache.has(key)) return;
	const now = overrides.now ?? Date.now;
	const cooldownMs = overrides.failureCooldownMs ?? CONNECTOR_PRIME_FAILURE_COOLDOWN_MS;
	const failedAt = connectorServerFailureAt.get(key);
	if (failedAt !== undefined && now() - failedAt < cooldownMs) {
		debug("connectors: background refresh waiting for the cooldown to end");
		return;
	}
	void loadConnectorServers(source, overrides);
}

function joinPendingConnectorRead(key: string, piDir: string, refreshCredentials?: () => Promise<void>): Promise<ConnectorInventoryRead> | undefined {
	const pending = connectorServerPending.get(key);
	if (pending) {
		pending.piDirs.add(piDir);
		pending.refreshCredentials ??= refreshCredentials;
	}
	return pending?.result;
}

function loadConnectorServers({ env, piDir }: ConnectorInventorySource, overrides: PrimeConnectorOverrides = {}, refreshCredentials?: () => Promise<void>): Promise<ConnectorInventoryRead> {
	const key = connectorMemoryKey(env);
	const pending = joinPendingConnectorRead(key, piDir, refreshCredentials);
	if (pending) return pending;
	const cacheKey = connectorCacheScopeKey(env);
	const piDirs = new Set([piDir]);
	const attempt = Promise.resolve().then(async (): Promise<ConnectorInventoryRead> => {
		const fail = (reason: string, cause: "authentication" | "inventory" = "inventory", error?: unknown): ConnectorInventoryRead => {
			const message = `connectors: ${reason}; required Calendar refuses this child without retry; account-default keeps any last good snapshot or declares no connectors`;
			if (error === undefined) debug(message);
			else debug(message, error);
			connectorServerFailureAt.set(key, (overrides.now ?? Date.now)());
			return { ok: false, cause };
		};
		try {
			const credentials = resolveClaudeOAuth(readCredentialFile, env);
			if (!credentials) {
				debug("connectors: connector credential files did not supply a token and organization ID; no inventory read");
				return { ok: false, cause: "credentials" };
			}
			const readInventory = (credentials: NonNullable<ReturnType<typeof resolveClaudeOAuth>>) => listAccountConnectors({
				credentials,
				// A hung inventory request must not outlive the deadline: the abort
				// surfaces as `ok: false` and starts the background prime cooldown.
				signal: AbortSignal.timeout(overrides.timeoutMs ?? CONNECTOR_PRIME_TIMEOUT_MS),
			});
			let inventory = await readInventory(credentials);
			const refresh = entry.refreshCredentials;
			if (inventory.ok === false && inventory.httpStatus === 401 && refresh) {
				let renewed = resolveClaudeOAuth(readCredentialFile, env);
				if (!renewed || renewed.accessToken === credentials.accessToken) {
					try {
						await refresh();
					} catch {
						// Check the stored token even if the local command failed after saving it.
						debug("connectors: Claude credential refresh command failed");
					}
					renewed = resolveClaudeOAuth(readCredentialFile, env);
				}
				if (!renewed || renewed.accessToken === credentials.accessToken) {
					return fail("Claude did not renew the rejected credential", "authentication");
				}
				inventory = await readInventory(renewed);
			}
			if (inventory.ok === false) {
				return fail(`inventory failed (${inventory.reason})`, inventory.httpStatus === 401 ? "authentication" : "inventory");
			}
			connectorServerCache.set(key, inventory);
			connectorServerFailureAt.delete(key);
			// The credential scope shares a fetch across Pi directories, but each
			// participating directory needs the completed snapshot for cold starts.
			for (const dir of piDirs) {
				if (writeCachedConnectors(inventory.connectors, cacheKey, undefined, dir)) {
					debug(`connectors: cached ${inventory.connectors.length} entries`);
				}
			}
			return inventory;
		} catch (error) {
			return fail("declaration lookup threw", "inventory", error);
		} finally {
			connectorServerPending.delete(key);
		}
	});
	const entry: PendingConnectorInventory = { result: attempt, piDirs, refreshCredentials };
	connectorServerPending.set(key, entry);
	return attempt;
}

/** Synchronous snapshot for the query path; `{}` until priming resolves. */
export function connectorServersSnapshot(claudeConfigDir?: string): Record<string, unknown> {
	return snapshotForSource(captureConnectorInventorySource(claudeConfigDir));
}

function snapshotForSource(source: ConnectorInventorySource): ConnectorServers {
	const ready = connectorServerCache.get(connectorMemoryKey(source.env));
	if (ready) return connectorMcpServers(ready);
	// Always start (or continue) the live fetch — the cache is a head start, not
	// a replacement, and the refresh keeps the next process current.
	primeForSource(source);
	// Fall back to the previous run's inventory, read synchronously. This is the
	// only thing that can populate turn 1 of a cold process, because priming
	// cannot finish before the first query is built.
	const cached = readCachedConnectors(connectorCacheScopeKey(source.env), undefined, source.piDir);
	if (!cached) return {};
	const servers = connectorMcpServers({ ok: true, complete: true, connectors: cached });
	if (Object.keys(servers).length === 0) return {};
	debug(() => `connectors: turn-1 declarations from cache — ${Object.keys(servers).join(", ")}`);
	return servers;
}
