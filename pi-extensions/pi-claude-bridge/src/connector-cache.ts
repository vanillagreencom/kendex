// Cross-PROCESS cache of the connector inventory.
//
//  primes the inventory at provider registration, but the fetch takes ~1.5s
// while the first query is built at ~0.5-0.8s, so turn 1 of a cold sidecar goes
// out with no declarations and preserves the failure this cache prevents.
//
// An in-process cache cannot help the consumer that needs it most. drovr builds
// a sidecar lazily on the first bridge round and, since their sidecars are
// per-SESSION, each chat starts a separate cold process. The
// cache therefore has to survive process boundaries.
//
// Keyed by credential scope, because that is what selects the account: the org
// UUID in the inventory request is ignored and only the credential decides whose
// connectors come back. Two accounts on one host must not share a cache entry.
//
// Everything here is best-effort. A missing, unreadable, corrupt, stale, or
// wrong-version cache returns undefined and the caller falls back to today's
// behaviour — the same fail-open contract as the inventory call itself.
//
// The ON-DISK FORMAT HAS AN EXTERNAL READER. drovr quarantines this
// bundle to its sidecar process, so rather than calling `listAccountConnectors`
// in-process it re-implements the reader half — path
// `<piUserDir()>/connector-cache/<sha256(scopeKey).hex[0..16]>.json`, where the
// scope key is CLAUDE_CONFIG_DIR with surrounding whitespace trimmed, or the
// literal `<default>` when it is unset or blank (`scopeKeyFor`),
// payload `{version, scope, savedAt, connectors}` where `scope` is the FULL
// sha256 hex of the scope key (version 2; version 1 stored the raw
// CLAUDE_CONFIG_DIR path, which is account-identifying and does not belong in
// a state file), 7-day max age — as the "is this connector installed" half of
// its write gate.
//
// That coupling fails OPEN on drift by design, so a format change degrades them
// from two gates to one rather than breaking them. It is still worth making the
// change knowingly: bump CACHE_VERSION so their staleness check rejects rather
// than misreads, and say so in the changelog. `unit-connector-cache.mjs` pins
// the path shape and payload keys.
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { piUserDir } from "./package-config.js";
import { debug } from "./debug.js";
import type { ConnectorEntry } from "./connector-inventory.js";

const CACHE_VERSION = 2;
/** Long enough to be useful across a machine's lifetime, short enough that a
 *  removed connector stops being declared without needing a manual purge. A
 *  stale entry is not dangerous — a connector that does not resolve simply
 *  fails to connect, which is the fail-open path — so this is hygiene, not a
 *  correctness boundary. */
const MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000;

/**
 * The published disk key must stay compatible with external readers (see the
 * module header). The in-memory key in connector-runtime.ts identifies which
 * credentials a read probes, so it also includes the resolved file-store path.
 */
export function scopeKeyFor(claudeConfigDir?: string): string {
	return claudeConfigDir?.trim() || "<default>";
}

export function connectorCacheScopeKey(env: NodeJS.ProcessEnv = process.env): string {
	return scopeKeyFor(env.CLAUDE_CONFIG_DIR);
}

// Full sha256 hex of a scope key. The filename keeps only the first 16 chars;
// the payload stores the whole digest so a truncated-hash collision (or a
// hand-copied file) is still caught by the scope check in readCachedConnectors.
function connectorCacheScopeDigest(scopeKey: string): string {
	return createHash("sha256").update(scopeKey).digest("hex");
}

/**
 * Our own state directory, not the Claude config dir. The credential directory
 * belongs to the CLI; the scope is encoded in the filename instead so we never
 * write into someone else's tree. Hashed rather than escaped because a config
 * dir is an arbitrary absolute path.
 */
export function connectorCachePath(scopeKey: string = connectorCacheScopeKey(), piDir: string = piUserDir()): string {
	const digest = connectorCacheScopeDigest(scopeKey).slice(0, 16);
	return join(piDir, "connector-cache", `${digest}.json`);
}

type Snapshot = { savedAt: number; connectors: unknown[] };

// A snapshot this scope may trust, whatever its age or emptiness: the reader
// and the writer apply the same version, scope and clock checks.
function readSnapshot(path: string, scopeKey: string, now: number): Snapshot | undefined {
	let raw: string;
	try {
		raw = readFileSync(path, "utf8");
	} catch {
		return undefined;
	}
	let parsed: any;
	try {
		parsed = JSON.parse(raw);
	} catch (error) {
		// A corrupt cache degrades to the no-cache path by contract, but silently
		// doing so on every turn is how a bad file hides forever.
		debug(`connector-cache: corrupt cache ${path}:`, error instanceof Error ? error.message : String(error));
		return undefined;
	}
	if (parsed?.version !== CACHE_VERSION) return undefined;
	// The scope digest is stored as well as hashed into the path: a truncated-
	// hash collision or a hand-copied file would otherwise hand one account
	// another's connectors, which is the exact failure the token-scoping note in
	// connector-inventory.ts warns about. The payload carries the digest, never
	// the raw scope key — a config-dir path is account-identifying and the
	// filename is already hashed for the same reason.
	if (parsed?.scope !== connectorCacheScopeDigest(scopeKey)) return undefined;
	const savedAt = typeof parsed?.savedAt === "number" ? parsed.savedAt : 0;
	if (!savedAt || savedAt > now) return undefined;
	if (!Array.isArray(parsed?.connectors)) return undefined;
	return { savedAt, connectors: parsed.connectors };
}

/**
 * Account-default queries do not wait for the live prime. A single small
 * `readFileSync` can supply declarations on their first turn.
 */
export function readCachedConnectors(
	scopeKey: string = connectorCacheScopeKey(),
	now: number = Date.now(),
	piDir: string = piUserDir(),
): ConnectorEntry[] | undefined {
	const snapshot = readSnapshot(connectorCachePath(scopeKey, piDir), scopeKey, now);
	if (!snapshot || now - snapshot.savedAt > MAX_AGE_MS) return undefined;
	const connectors = snapshot.connectors.filter(
		(entry: any) => entry && typeof entry.name === "string" && entry.name.trim(),
	);
	return connectors.length > 0 ? (connectors as ConnectorEntry[]) : undefined;
}

/**
 * Best-effort write; a failure here must never affect the turn. `savedAt` is
 * when the inventory was read, not when it is written, and a newer valid
 * snapshot, empty ones included, is kept: a long-running process holds its
 * read in memory while another process may save a later one, such as the read
 * after a connector was disconnected.
 */
export function writeCachedConnectors(
	connectors: ConnectorEntry[],
	scopeKey: string = connectorCacheScopeKey(),
	savedAt: number = Date.now(),
	piDir: string = piUserDir(),
): boolean {
	if (!Array.isArray(connectors)) return false;
	const path = connectorCachePath(scopeKey, piDir);
	const existing = readSnapshot(path, scopeKey, Date.now());
	if (existing && existing.savedAt > savedAt) {
		debug(`connector-cache: kept newer snapshot ${path}`);
		return false;
	}
	try {
		mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
		writeFileSync(
			path,
			JSON.stringify({ version: CACHE_VERSION, scope: connectorCacheScopeDigest(scopeKey), savedAt, connectors }),
			{ mode: 0o600 },
		);
		return true;
	} catch (error) {
		// Best-effort by contract, but a persistent write failure means every cold
		// process re-loses the turn-1 race this cache exists to win — say so.
		debug(`connector-cache: write failed ${path}:`, error instanceof Error ? error.message : String(error));
		return false;
	}
}
