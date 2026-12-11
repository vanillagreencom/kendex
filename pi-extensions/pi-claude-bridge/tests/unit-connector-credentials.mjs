import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { credentialCandidatePaths, readClaudeOAuthSource, resolveClaudeOAuth } from "../src/connector-inventory.ts";

const resolveFileOAuth = (read, env) => resolveClaudeOAuth(read, env, { platform: "linux" });

describe("credential resolution", () => {
	it("reads only the selected macOS Keychain login when the credential files are absent", () => {
		const defaultService = "Claude Code-credentials";
		const explicitDefaultService = "Claude Code-credentials-73482090";
		for (const { platform = "darwin", configDir, secureDir, service, token, readKind = "missing", outcome } of [
			{ service: defaultService, token: "implicit-login", outcome: "found" },
			{ configDir: "/h/.claude", service: explicitDefaultService, token: "explicit-login", outcome: "found" },
			{ configDir: "/h/.claude", service: explicitDefaultService, outcome: "missing" },
			{ configDir: "/h/.claude", service: explicitDefaultService, readKind: "unavailable", outcome: "keychain" },
			{ configDir: "/acct-b", service: "Claude Code-credentials-6ac9ff3f", token: "profile-login", outcome: "found" },
			{ configDir: "/h/.claude", secureDir: "/acct-b", service: "Claude Code-credentials-6ac9ff3f", token: "profile-login", outcome: "found" },
			{ configDir: "/acct-b", secureDir: "", service: defaultService, token: "implicit-login", outcome: "found" },
			{ platform: "linux", configDir: "/acct-b", outcome: "missing" },
		]) {
			const reads = [];
			const resolved = readClaudeOAuthSource(() => undefined, { HOME: "/h", CLAUDE_CONFIG_DIR: configDir, CLAUDE_SECURESTORAGE_CONFIG_DIR: secureDir }, {
				platform,
				readKeychain: (name) => {
					reads.push(name);
					// The unsuffixed login exists even when an explicit lookup misses.
					const accessToken = name === defaultService ? "implicit-login" : name === service ? token : undefined;
					return accessToken ? { kind: "found", raw: JSON.stringify({ claudeAiOauth: { accessToken } }) } : { kind: readKind };
				},
			});
			assert.deepEqual(reads, service ? [service] : []);
			assert.deepEqual(resolved, token ? { kind: outcome, source: {
				accessToken: token, credentialDir: secureDir ?? configDir ?? "",
				organizationUuid: "00000000-0000-0000-0000-000000000000",
			} } : { kind: outcome });
		}
	});

	it("reads token and org UUID from separate files", () => {
		const files = {
			"/h/.claude/.credentials.json": JSON.stringify({ claudeAiOauth: { accessToken: "tok" } }),
			"/h/.claude.json": JSON.stringify({ oauthAccount: { organizationUuid: "org" } }),
		};
		for (const env of [
			{ HOME: "/h" },
			{ HOME: "/h", CLAUDE_CONFIG_DIR: "/separate", CLAUDE_SECURESTORAGE_CONFIG_DIR: "" },
		]) {
			const got = resolveFileOAuth((p) => files[p], env);
			assert.deepEqual(got, { accessToken: "tok", organizationUuid: "org" }, JSON.stringify(env));
		}
	});

	it("prefers CLAUDE_CONFIG_DIR over HOME so per-account sidecars stay isolated", () => {
		const files = {
			"/acct-b/.credentials.json": JSON.stringify({ claudeAiOauth: { accessToken: "b-tok" } }),
			"/acct-b/.claude.json": JSON.stringify({ oauthAccount: { organizationUuid: "b-org" } }),
			"/h/.claude/.credentials.json": JSON.stringify({ claudeAiOauth: { accessToken: "a-tok" } }),
			"/h/.claude.json": JSON.stringify({ oauthAccount: { organizationUuid: "a-org" } }),
		};
		const got = resolveFileOAuth((p) => files[p], { HOME: "/h", CLAUDE_CONFIG_DIR: "/acct-b" });
		assert.deepEqual(got, { accessToken: "b-tok", organizationUuid: "b-org" });
	});

	it("skips a corrupt file instead of letting it mask a later good one", () => {
		const files = {
			"/h/.claude/.credentials.json": "{ not json",
			"/h/.claude/.claude.json": JSON.stringify({
				claudeAiOauth: { accessToken: "tok" },
				oauthAccount: { organizationUuid: "org" },
			}),
		};
		const got = resolveFileOAuth((p) => files[p], { HOME: "/h" });
		assert.deepEqual(got, { accessToken: "tok", organizationUuid: "org" });
	});

	it("returns undefined when either half is missing", () => {
		for (const [name, files] of [
			["token only", { "/h/.claude/.credentials.json": JSON.stringify({ claudeAiOauth: { accessToken: "tok" } }) }],
			["organization only", { "/h/.claude.json": JSON.stringify({ oauthAccount: { organizationUuid: "org" } }) }],
			["empty", {}],
		]) {
			assert.equal(resolveFileOAuth((p) => files[p], { HOME: "/h" }), undefined, name);
		}
	});

	it("probes ONLY the CLAUDE_CONFIG_DIR root when it is set (no HOME fallback)", () => {
		// A managed profile with a missing .credentials.json must NOT silently
		// borrow the default account's token — that is a confident, well-formed
		// answer for the wrong account.
		const paths = credentialCandidatePaths({ HOME: "/h", CLAUDE_CONFIG_DIR: "/cfg" });
		assert.deepEqual(paths, ["/cfg/.credentials.json", "/cfg/.claude.json"]);
	});

	it("reads alternate HOME metadata but never probes an alternate credential file", () => {
		const paths = credentialCandidatePaths({ HOME: "/h" });
		assert.deepEqual(paths, [
			"/h/.claude/.credentials.json",
			"/h/.claude/.claude.json",
			"/h/.claude.json",
		]);
	});

	it("a managed profile missing its credentials resolves nothing rather than the default account", () => {
		const files = {
			// Default account fully present under HOME…
			"/h/.claude/.credentials.json": JSON.stringify({ claudeAiOauth: { accessToken: "default-tok" } }),
			"/h/.claude.json": JSON.stringify({ oauthAccount: { organizationUuid: "default-org" } }),
		};
		// …but the selected profile dir is empty: no borrowing.
		const got = resolveFileOAuth((p) => files[p], { HOME: "/h", CLAUDE_CONFIG_DIR: "/profiles/b" });
		assert.equal(got, undefined);
	});
});

