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
import { type CredentialRefreshOutcome } from "./account-host.js";
import { connectorCacheScopeKey, readCachedConnectors, writeCachedConnectors } from "./connector-cache.js";
import { CLAUDE_KEYCHAIN_UNAVAILABLE, connectorServerName, connectorServerNamespace, listAccountConnectors, readClaudeOAuthSource, selectClaudeCredentialStore, type ClaudeOAuthSource, type ConnectorInventory } from "./connector-inventory.js";
import { connectorDeclarationsDisabled, connectorMcpDeclarations, connectorMcpServers } from "./connectors.js";
import { debug } from "./debug.js";
import { piUserDir } from "./package-config.js";

export type SessionConnectorScope = "account-default" | "none" | "required-google-calendar";
type ScopedConnectors = Exclude<SessionConnectorScope, "account-default">;
type CalendarScope = { scope: "required-google-calendar"; calendarIds?: readonly string[] };
type ConnectorSelection = { scope: "account-default" | "none"; calendarIds?: never } | CalendarScope;

const SESSION_CONNECTOR_SCOPES = Symbol.for("kendex.pi.claude-bridge.connector-scopes.v1");
// Bound registrations from embedding hosts that never emit Pi shutdown.
// Reject a new registration rather than evict a live session to account default.
const MAX_SCOPED_SESSIONS = 1024;
const host = globalThis as Record<symbol, unknown>;
// Keep the v1 strings for unrestricted selections. A v1 reader encounters the
// restricted object as an unknown scope and refuses to launch the child.
type StoredScope = ScopedConnectors | CalendarScope;
const sessionScopes = (host[SESSION_CONNECTOR_SCOPES] ??= new Map<string, StoredScope>()) as Map<string, StoredScope>;

export function setSessionConnectorScope(sessionId: string, scope: SessionConnectorScope, calendarIds?: readonly string[]): void {
	if (typeof sessionId !== "string") throw new TypeError("A connector scope needs a Pi session ID.");
	let selection: CalendarScope | undefined;
	if (calendarIds !== undefined) {
		if (scope !== "required-google-calendar" || !Array.isArray(calendarIds)) {
			throw new TypeError("Calendar IDs must be an array used with the required Google Calendar scope.");
		}
		const ids = [...calendarIds];
		if (ids.some((id) => typeof id !== "string" || id.length === 0)) {
			throw new TypeError("Calendar IDs must be non-empty strings.");
		}
		selection = { scope, calendarIds: ids };
	}
	switch (scope) {
		case "account-default":
			sessionScopes.delete(sessionId);
			return;
		case "none":
		case "required-google-calendar":
			if (sessionScopes.size >= MAX_SCOPED_SESSIONS && !sessionScopes.has(sessionId)) {
				throw new Error("Cannot scope another Pi session: release an existing connector scope first.");
			}
			sessionScopes.set(sessionId, selection ?? scope);
			return;
		default: {
			const unexpected: never = scope;
			throw new TypeError(`Unknown Pi session connector scope: ${unexpected}`);
		}
	}
}

export function sessionConnectorScope(sessionId: string | undefined): ConnectorSelection {
	const entry = sessionId === undefined ? undefined : sessionScopes.get(sessionId);
	return typeof entry === "object" ? entry : { scope: entry ?? "account-default" };
}

const requiredConnectorMessages = {
	disabled: "Account connectors are off. Enable them and retry.",
	declarations: "Connector declarations are off. Turn them on and retry.",
	authentication: "Claude is not connected. Sign in to Claude and retry.",
	refreshLaunch: "Claude Code could not run to renew the sign-in. Check the configured Claude executable and retry.",
	refreshTimeout: "Claude Code timed out renewing the sign-in. Retry the turn.",
	credentials: "The bridge could not read the connector list. Retry the turn.",
	keychain: CLAUDE_KEYCHAIN_UNAVAILABLE,
	inventory: "The connector list is unavailable. Retry the turn.",
	calendar: "Google Calendar is not available. Check its connection and retry.",
} as const;

export type RequiredConnectorCause = keyof typeof requiredConnectorMessages;

export class RequiredConnectorUnavailable extends Error {
	readonly code = "required_connector_unavailable";
	readonly cause: RequiredConnectorCause;

	constructor(cause: RequiredConnectorCause) {
		super(requiredConnectorMessages[cause]);
		this.cause = cause;
		debug(`${this.code}: ${cause}`);
	}

	get streamDetails() {
		return { rawStopReason: this.code, requiredConnectorCause: this.cause };
	}
}

type ConnectorServers = Record<string, unknown>;
export type ConnectorQueryScope = {
	enableCloudMcp: boolean;
	nativeCloudDiscovery: boolean;
	connectorServers: ConnectorServers;
	requiredServer?: { name: string; toolNamespace: string; credentialDir: string; calendarIds?: readonly string[] };
};

export function accountDefaultConnectorQueryScope(enabled: boolean, childEnv: NodeJS.ProcessEnv): ConnectorQueryScope {
	return accountDefaultScopeForSource(enabled, captureConnectorInventorySource(undefined, childEnv));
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
	scope: () => ConnectorSelection,
	connectorsEnabled: () => boolean,
	source: ConnectorInventorySource,
	refresh: (credentialDir: string, signal: AbortSignal) => Promise<CredentialRefreshOutcome>,
): PreparedConnectorInventory | undefined {
	const eligible = () => scope().scope === "required-google-calendar" && requiredConnectorRefusal(connectorsEnabled()) === undefined;
	if (!eligible()) return undefined;
	const renewal = new AbortController();
	const { signal } = renewal;
	const result = loadConnectorServers(source).then(async (inventory): Promise<ConnectorInventoryRead> => {
		if (!("renewal" in inventory)) return inventory;
		if (signal.aborted || !eligible()) return authenticationFailure;
		const { renewal: rejected } = inventory;
		const replacementFrom = (read: ReturnType<typeof readCredentials>) =>
			read.kind === "found" && sameCredentialStore(read.source, rejected) && read.source.accessToken !== rejected.accessToken
				? read : undefined;
		let read = readCredentials(source);
		let replacement = replacementFrom(read);
		let outcome: CredentialRefreshOutcome | undefined;
		if (!replacement && read.kind !== "keychain") {
			// Requests may each start a child. Claude Code locks OAuth refresh
			// across processes, so the bridge does not add another lock.
			outcome = await refresh(rejected.credentialDir, signal);
			if (signal.aborted || outcome === "cancelled") return authenticationFailure;
			read = readCredentials(source);
			replacement = replacementFrom(read);
		}
		if (replacement) {
			const retried = await loadConnectorServers(source, {}, replacement);
			if (signal.aborted) return authenticationFailure;
			if (!("renewal" in retried)) return retried;
		}
		if (outcome === "launch-failed") return { ok: false, cause: "refreshLaunch" };
		if (read.kind === "keychain" || (read.kind === "found" && read.keychainFailed)) return keychainFailure;
		if (!replacement && outcome === "timeout") return { ok: false, cause: "refreshTimeout" };
		return authenticationFailure;
	});
	return { result, release: () => renewal.abort() };
}

export function resolveConnectorQueryScope(
	{ scope, calendarIds }: ConnectorSelection,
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
			const calendar = "Google Calendar";
			const name = connectorServerName(calendar);
			const declaration = connectorMcpDeclarations(inventory.connectors)[name];
			if (!declaration) throw new RequiredConnectorUnavailable("calendar");
			return {
				enableCloudMcp: true, nativeCloudDiscovery: false, connectorServers: { [name]: declaration },
				requiredServer: { name, toolNamespace: connectorServerNamespace(calendar), credentialDir: inventory.credentialDir, calendarIds },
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
type InventoryFailure = { ok: false; cause: "authentication" | "credentials" | "inventory" | "keychain" | "refreshLaunch" | "refreshTimeout" };
export type ConnectorInventoryRead = (CompleteInventory & { credentialDir: string }) | InventoryFailure;
const authenticationFailure = { ok: false, cause: "authentication" } as const;
const keychainFailure = { ok: false, cause: "keychain" } as const;
type RenewableInventoryFailure = typeof authenticationFailure & { renewal: ClaudeOAuthSource };
type SharedInventoryRead = ConnectorInventoryRead | RenewableInventoryFailure;
type PreparedConnectorInventory = {
	result: Promise<ConnectorInventoryRead>;
	release(): void;
};
function sameCredentialStore(a: ClaudeOAuthSource, b: ClaudeOAuthSource): boolean {
	// Claude Code may move a login from a file to Keychain during renewal.
	return a.credentialDir === b.credentialDir;
}
// A consumer's own version-2 snapshot: where it lives and the key it is saved
// under. Consumers that share one inventory read can differ in Pi directory and
// in whether they have a version-2 key at all; every one with a key has the
// same key.
type SnapshotTarget = { piDir: string; diskKey: string };
type PendingConnectorInventory = {
	result: Promise<SharedInventoryRead>;
	targets: Map<string, SnapshotTarget>;
	credentials: ClaudeOAuthSource;
};
// `saved` names the snapshots already written from this inventory, so a warm
// consumer saves its own snapshot once rather than on every turn. `fetchedAt`
// stamps every snapshot written from it, so a warm write neither renews the
// snapshot's age nor replaces a later read another process saved.
type ReadyInventory = { inventory: CompleteInventory; fetchedAt: number; saved: Set<string> };
const connectorServerCache = new Map<string, ReadyInventory>();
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

/** Overrides for tests; production callers use the defaults. */
export type PrimeConnectorOverrides = {
	timeoutMs?: number;
	failureCooldownMs?: number;
	now?: () => number;
};

function connectorMemoryKey({ store }: ConnectorInventorySource): string {
	return JSON.stringify([store.selector, store.fileDir]);
}

function connectorDiskKey({ env, store }: ConnectorInventorySource): string | undefined {
	const configDir = env.CLAUDE_CONFIG_DIR ?? "";
	// The version-2 disk key is shared with readers that know only the config
	// directory and hash its original spelling.
	if (configDir !== store.selector || configDir !== configDir.trim()) return undefined;
	return connectorCacheScopeKey(env);
}

// Disk eligibility belongs to each consumer, not to whichever one started the
// shared read: a consumer that cannot use the version-2 key saves nothing, and
// one that can saves only into its own Pi directory.
function snapshotTarget(source: ConnectorInventorySource): SnapshotTarget | undefined {
	const diskKey = connectorDiskKey(source);
	return diskKey === undefined ? undefined : { piDir: source.piDir, diskKey };
}

function snapshotTargetId({ piDir, diskKey }: SnapshotTarget): string {
	return JSON.stringify([piDir, diskKey]);
}

function addSnapshotTarget(targets: Map<string, SnapshotTarget>, source: ConnectorInventorySource): void {
	const target = snapshotTarget(source);
	if (target) targets.set(snapshotTargetId(target), target);
}

function saveSnapshot(ready: ReadyInventory, target: SnapshotTarget | undefined): void {
	if (target === undefined) return;
	const id = snapshotTargetId(target);
	if (ready.saved.has(id)) return;
	ready.saved.add(id);
	const { connectors } = ready.inventory;
	if (writeCachedConnectors(connectors, target.diskKey, ready.fetchedAt, target.piDir)) {
		debug(`connectors: cached ${connectors.length} entries`);
	}
}

// A completed read in memory, after saving the consumer's own snapshot.
function readyInventory(source: ConnectorInventorySource): CompleteInventory | undefined {
	const ready = connectorServerCache.get(connectorMemoryKey(source));
	if (ready === undefined) return undefined;
	saveSnapshot(ready, snapshotTarget(source));
	return ready.inventory;
}

// The child environment, not the resolved transcript directory, distinguishes
// an implicit login from an explicitly selected default path.
export function connectorCredentialEnv(claudeConfigDir?: string, base: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv {
	return {
		CLAUDE_CONFIG_DIR: claudeConfigDir ?? base.CLAUDE_CONFIG_DIR,
		CLAUDE_SECURESTORAGE_CONFIG_DIR: base.CLAUDE_SECURESTORAGE_CONFIG_DIR,
		HOME: base.HOME,
		USERPROFILE: base.USERPROFILE,
	};
}

type ConnectorInventorySource = {
	env: NodeJS.ProcessEnv;
	piDir: string;
	store: ReturnType<typeof selectClaudeCredentialStore>;
};

export function captureConnectorInventorySource(claudeConfigDir?: string, base?: NodeJS.ProcessEnv): ConnectorInventorySource {
	const env = connectorCredentialEnv(claudeConfigDir, base);
	return { env, store: selectClaudeCredentialStore(env), piDir: piUserDir() };
}

function readCredentials(source: ConnectorInventorySource) {
	return readClaudeOAuthSource(readCredentialFile, source.env, { store: source.store });
}

// Account-default callers prime on registration and read a synchronous
// snapshot. Only an explicit required-connector query waits for live results
// and bypasses the background prime's cooldown.
export function primeConnectorServers(claudeConfigDir?: string, overrides: PrimeConnectorOverrides = {}): void {
	primeForSource(captureConnectorInventorySource(claudeConfigDir), overrides);
}

function primeForSource(source: ConnectorInventorySource, overrides: PrimeConnectorOverrides = {}): void {
	if (readyInventory(source)) return;
	const key = connectorMemoryKey(source);
	const now = overrides.now ?? Date.now;
	const cooldownMs = overrides.failureCooldownMs ?? CONNECTOR_PRIME_FAILURE_COOLDOWN_MS;
	const failedAt = connectorServerFailureAt.get(key);
	if (failedAt !== undefined && now() - failedAt < cooldownMs) {
		debug("connectors: background refresh waiting for the cooldown to end");
		return;
	}
	const read = readCredentials(source);
	if (read.kind === "found" && joinPendingConnectorRead(key, source, read.source)) return;
	void loadConnectorServers(source, overrides, read);
}

// A read's outcome answers only for the token it sent: a request that renewed
// while another session's expired-token read was in flight would otherwise take
// that read's HTTP 401 as rejection of the replacement token.
function joinPendingConnectorRead(key: string, source: ConnectorInventorySource, credentials: ClaudeOAuthSource): PendingConnectorInventory | undefined {
	const pending = connectorServerPending.get(key);
	if (!pending) return undefined;
	const sent = pending.credentials;
	if (!sameCredentialStore(sent, credentials) || sent.accessToken !== credentials.accessToken
		|| sent.organizationUuid !== credentials.organizationUuid) return undefined;
	addSnapshotTarget(pending.targets, source);
	return pending;
}

function loadConnectorServers(
	source: ConnectorInventorySource,
	overrides: PrimeConnectorOverrides = {},
	read = readCredentials(source),
): Promise<SharedInventoryRead> {
	if (read.kind === "keychain") {
		debug("connectors: Keychain read unavailable; no inventory read");
		return Promise.resolve(keychainFailure);
	}
	if (read.kind === "missing") {
		debug("connectors: no usable OAuth credentials; no inventory read");
		return Promise.resolve({ ok: false, cause: "credentials" });
	}
	const credentials = read.source;
	const key = connectorMemoryKey(source);
	const pending = joinPendingConnectorRead(key, source, credentials);
	if (pending) return pending.result;
	const targets = new Map<string, SnapshotTarget>();
	addSnapshotTarget(targets, source);
	const result = Promise.resolve().then(async (): Promise<SharedInventoryRead> => {
		const fail = (reason: string, failure: InventoryFailure | RenewableInventoryFailure = { ok: false, cause: "inventory" }) => {
			debug(`connectors: ${reason}`);
			connectorServerFailureAt.set(key, (overrides.now ?? Date.now)());
			return failure;
		};
		try {
			// The wall clock, not `overrides.now`, which drives only the cooldown:
			// the stamp is compared with snapshots other processes saved.
			const fetchedAt = Date.now();
			const inventory = await listAccountConnectors({
				credentials,
				signal: AbortSignal.timeout(overrides.timeoutMs ?? CONNECTOR_PRIME_TIMEOUT_MS),
			});
			if (inventory.ok === false) {
				return fail(`inventory failed (${inventory.reason})`, inventory.httpStatus === 401
					? { ...authenticationFailure, renewal: credentials }
					: undefined);
			}
			// A nonempty response with no known install states cannot replace
			// declarations from a usable read. A genuine empty account still can.
			if (inventory.connectors.length > 0 && inventory.connectors.every(({ installState }) => installState === undefined || installState === "unknown")) {
				return fail("inventory returned only unknown connector states");
			}
			const ready = { inventory, fetchedAt, saved: new Set<string>() };
			connectorServerCache.set(key, ready);
			connectorServerFailureAt.delete(key);
			// The credential scope shares a fetch across Pi directories, but each
			// participating consumer needs its completed snapshot for cold starts.
			for (const target of targets.values()) saveSnapshot(ready, target);
			return { ...inventory, credentialDir: credentials.credentialDir };
		} catch {
			return fail("declaration lookup threw");
		} finally {
			// A read under other credentials may have replaced this entry.
			if (connectorServerPending.get(key)?.result === result) connectorServerPending.delete(key);
		}
	});
	connectorServerPending.set(key, { result, targets, credentials });
	return result;
}

/** Synchronous snapshot for the query path; `{}` until priming resolves. */
export function connectorServersSnapshot(claudeConfigDir?: string): Record<string, unknown> {
	return snapshotForSource(captureConnectorInventorySource(claudeConfigDir));
}

function snapshotForSource(source: ConnectorInventorySource): ConnectorServers {
	const ready = readyInventory(source);
	if (ready) return connectorMcpServers(ready);
	// Always start (or continue) the live fetch — the cache is a head start, not
	// a replacement, and the refresh keeps the next process current.
	primeForSource(source);
	// Fall back to the previous run's inventory, read synchronously. This is the
	// only thing that can populate turn 1 of a cold process, because priming
	// cannot finish before the first query is built.
	const cacheKey = connectorDiskKey(source);
	const cached = cacheKey === undefined ? undefined : readCachedConnectors(cacheKey, undefined, source.piDir);
	if (!cached) return {};
	const servers = connectorMcpServers({ ok: true, complete: true, connectors: cached });
	if (Object.keys(servers).length === 0) return {};
	debug(() => `connectors: turn-1 declarations from cache — ${Object.keys(servers).join(", ")}`);
	return servers;
}
