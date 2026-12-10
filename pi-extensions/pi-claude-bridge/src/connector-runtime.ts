// Connector prime/snapshot host: the per-credential-scope inventory cache the
// account-default query path reads synchronously. Extracted from index.ts —
// this is process-lifetime runtime state, not provider streaming logic.
//
// Connector declarations for the query path, cached per credential scope. The
// inventory is one HTTPS round trip; account-default turns do not wait for it.
// Keyed by CLAUDE_CONFIG_DIR because that is what selects the
// account — the org UUID in the request path is ignored, so two accounts on
// one host differ only by which credential directory was read.
//
import { readFileSync as nodeReadFileSync } from "node:fs";
import { readCachedConnectors, scopeKeyFor, writeCachedConnectors } from "./connector-cache.js";
import { connectorServerName, listAccountConnectors, resolveClaudeOAuth } from "./connector-inventory.js";
import { connectorDeclarationsDisabled, connectorMcpServers } from "./connectors.js";
import { debug } from "./debug.js";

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

export class RequiredConnectorUnavailable extends Error {
	readonly code = "required_connector_unavailable";

	constructor(reason: string) {
		super(`Google Calendar is required for this Pi session. ${reason}`);
	}
}

type ConnectorServers = Record<string, unknown>;
export type ConnectorQueryScope = {
	enableCloudMcp: boolean;
	nativeCloudDiscovery: boolean;
	connectorServers: ConnectorServers;
};

export function accountDefaultConnectorQueryScope(enabled: boolean, claudeConfigDir?: string): ConnectorQueryScope {
	return {
		enableCloudMcp: enabled,
		nativeCloudDiscovery: enabled,
		connectorServers: enabled ? connectorServersSnapshot(claudeConfigDir) : {},
	};
}

export function resolveConnectorQueryScope(
	scopeForChild: () => SessionConnectorScope,
	enabled: boolean,
	claudeConfigDir?: string,
): ConnectorQueryScope | Promise<ConnectorQueryScope> {
	const scope = scopeForChild();
	switch (scope) {
		case "account-default":
			return accountDefaultConnectorQueryScope(enabled, claudeConfigDir);
		case "none":
			return { enableCloudMcp: false, nativeCloudDiscovery: false, connectorServers: {} };
		case "required-google-calendar": {
			if (!enabled) throw new RequiredConnectorUnavailable("Account connectors are disabled.");
			if (connectorDeclarationsDisabled()) {
				throw new RequiredConnectorUnavailable("CLAUDE_BRIDGE_CONNECTOR_DECLARE disables explicit declarations. Unset it or set it to on.");
			}
			const name = connectorServerName("Google Calendar");
			const calendarOnly = (calendar: unknown): ConnectorQueryScope => ({
				enableCloudMcp: true, nativeCloudDiscovery: false, connectorServers: { [name]: calendar },
			});
			const ready = connectorServerCache.get(connectorScopeKey(claudeConfigDir))?.[name];
			if (ready) return calendarOnly(ready);
			// Disk snapshots may still list a removed Calendar. A negative live
			// snapshot must also refresh so a connection made since then can work.
			return loadConnectorServers(claudeConfigDir).then((inventory) => {
				if (scopeForChild() !== scope) return resolveConnectorQueryScope(scopeForChild, enabled, claudeConfigDir);
				if (inventory.ok === false) throw new RequiredConnectorUnavailable(`Could not read the account connector inventory: ${inventory.reason}`);
				const calendar = inventory.servers[name];
				if (calendar) return calendarOnly(calendar);
				throw new RequiredConnectorUnavailable("The account connector inventory has no usable Google Calendar server. Check the connection and retry.");
			});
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

type ConnectorServerLoad = { ok: true; servers: ConnectorServers } | { ok: false; reason: string };
const connectorServerCache = new Map<string, ConnectorServers>();
const connectorServerPending = new Map<string, Promise<ConnectorServerLoad>>();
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

/** Overrides for tests; production callers use the defaults. */
export type PrimeConnectorOverrides = {
	timeoutMs?: number;
	failureCooldownMs?: number;
	now?: () => number;
};

function connectorScopeKey(claudeConfigDir: string | undefined = process.env.CLAUDE_CONFIG_DIR): string {
	// One rule for every scope key — the on-disk cache and this in-memory cache
	// must name the same scopes (see scopeKeyFor).
	return scopeKeyFor(claudeConfigDir);
}

// Credential resolution env for a selected scope: managed requests always pass
// their RESOLVED dir (accountSessionScope), so the parent's CLAUDE_CONFIG_DIR
// never leaks into another profile's lookup; legacy passes undefined and keeps
// the process-env rule.
export function connectorCredentialEnv(claudeConfigDir: string | undefined = process.env.CLAUDE_CONFIG_DIR): NodeJS.ProcessEnv {
	const env = { ...process.env };
	if (claudeConfigDir?.trim()) env.CLAUDE_CONFIG_DIR = claudeConfigDir.trim();
	else delete env.CLAUDE_CONFIG_DIR;
	return env;
}

// Account-default callers prime on registration and read a synchronous
// snapshot. Only an explicit required-connector query waits for live results
// and bypasses the background prime's cooldown.
export function primeConnectorServers(claudeConfigDir?: string, overrides: PrimeConnectorOverrides = {}): void {
	const key = connectorScopeKey(claudeConfigDir);
	if (connectorServerCache.has(key) || connectorServerPending.has(key)) return;
	const now = overrides.now ?? Date.now;
	const cooldownMs = overrides.failureCooldownMs ?? CONNECTOR_PRIME_FAILURE_COOLDOWN_MS;
	const failedAt = connectorServerFailureAt.get(key);
	if (failedAt !== undefined && now() - failedAt < cooldownMs) {
		debug("connectors: prime cooling down after failure; declaring none until retry window opens");
		return;
	}
	void loadConnectorServers(claudeConfigDir, overrides);
}

function loadConnectorServers(claudeConfigDir?: string, overrides: PrimeConnectorOverrides = {}): Promise<ConnectorServerLoad> {
	const key = connectorScopeKey(claudeConfigDir);
	const pending = connectorServerPending.get(key);
	if (pending) return pending;
	const attempt = Promise.resolve().then(async (): Promise<ConnectorServerLoad> => {
		const fail = (reason: string): ConnectorServerLoad => {
			connectorServerFailureAt.set(key, (overrides.now ?? Date.now)());
			return { ok: false, reason };
		};
		try {
			const credentials = resolveClaudeOAuth(readCredentialFile, connectorCredentialEnv(claudeConfigDir));
			if (!credentials) {
				debug("connectors: no OAuth credentials; declaring none (will retry)");
				return { ok: false, reason: "Claude OAuth credentials were not found." };
			}
			const inventory = await listAccountConnectors({
				credentials,
				// A hung inventory request must not outlive the deadline: the abort
				// surfaces as `ok: false` and takes the cooldown path below.
				signal: AbortSignal.timeout(overrides.timeoutMs ?? CONNECTOR_PRIME_TIMEOUT_MS),
			});
			if (!inventory.ok) {
				debug(`connectors: inventory failed (${inventory.reason}); declaring none (will retry after cooldown)`);
				return fail(inventory.reason);
			}
			const servers = connectorMcpServers(inventory);
			debug(() => `connectors: declaring ${Object.keys(servers).length} of ${inventory.connectors.length} installed ${Object.keys(servers).join(", ") || "none"}`);
			connectorServerCache.set(key, servers);
			connectorServerFailureAt.delete(key);
			// Persist completed inventories, including an empty account.
			if (writeCachedConnectors(inventory.connectors, key)) {
				debug(`connectors: cached ${inventory.connectors.length} entries`);
			}
			return { ok: true, servers };
		} catch (error) {
			debug("connectors: declaration lookup threw; declaring none (will retry after cooldown)", error);
			return fail("Connector lookup failed.");
		} finally {
			connectorServerPending.delete(key);
		}
	});
	connectorServerPending.set(key, attempt);
	return attempt;
}

/** Synchronous snapshot for the query path; `{}` until priming resolves. */
export function connectorServersSnapshot(claudeConfigDir?: string): Record<string, unknown> {
	const key = connectorScopeKey(claudeConfigDir);
	const ready = connectorServerCache.get(key);
	if (ready) return ready;
	// Always start (or continue) the live fetch — the cache is a head start, not
	// a replacement, and the refresh keeps the next process current.
	primeConnectorServers(claudeConfigDir);
	// Fall back to the previous run's inventory, read synchronously. This is the
	// only thing that can populate turn 1 of a cold process, because priming
	// cannot finish before the first query is built.
	const cached = readCachedConnectors(key);
	if (!cached) return {};
	const servers = connectorMcpServers({ ok: true, complete: true, connectors: cached });
	if (Object.keys(servers).length === 0) return {};
	debug(() => `connectors: turn-1 declarations from cache — ${Object.keys(servers).join(", ")}`);
	return servers;
}
