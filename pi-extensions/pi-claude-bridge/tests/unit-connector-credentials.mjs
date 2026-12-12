import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { join, resolve } from "node:path";
import { credentialCandidatePaths, readClaudeOAuthSource, resolveClaudeOAuth } from "../src/connector-inventory.ts";

const resolveFileOAuth = (read, env) => resolveClaudeOAuth(read, env, { platform: "linux" });
const home = resolve("/h");
const homeStore = join(home, ".claude");
const accountStore = resolve("/acct-b");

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
			[join(homeStore, ".credentials.json")]: JSON.stringify({ claudeAiOauth: { accessToken: "tok" } }),
			[join(home, ".claude.json")]: JSON.stringify({ oauthAccount: { organizationUuid: "org" } }),
		};
		for (const env of [
			{ HOME: home },
			{ HOME: home, CLAUDE_CONFIG_DIR: resolve("/separate"), CLAUDE_SECURESTORAGE_CONFIG_DIR: "" },
		]) {
			const got = resolveFileOAuth((p) => files[p], env);
			assert.deepEqual(got, { accessToken: "tok", organizationUuid: "org" }, JSON.stringify(env));
		}
	});

	it("prefers CLAUDE_CONFIG_DIR over HOME so per-account sidecars stay isolated", () => {
		const files = {
			[join(accountStore, ".credentials.json")]: JSON.stringify({ claudeAiOauth: { accessToken: "b-tok" } }),
			[join(accountStore, ".claude.json")]: JSON.stringify({ oauthAccount: { organizationUuid: "b-org" } }),
			[join(homeStore, ".credentials.json")]: JSON.stringify({ claudeAiOauth: { accessToken: "a-tok" } }),
			[join(home, ".claude.json")]: JSON.stringify({ oauthAccount: { organizationUuid: "a-org" } }),
		};
		const got = resolveFileOAuth((p) => files[p], { HOME: home, CLAUDE_CONFIG_DIR: accountStore });
		assert.deepEqual(got, { accessToken: "b-tok", organizationUuid: "b-org" });
	});

	it("reads legacy home metadata with only the secure-storage override set", () => {
		const files = {
			[join(accountStore, ".credentials.json")]: JSON.stringify({ claudeAiOauth: { accessToken: "selected-tok" } }),
			[join(homeStore, ".credentials.json")]: JSON.stringify({ claudeAiOauth: { accessToken: "default-tok" } }),
			[join(home, ".claude.json")]: JSON.stringify({ oauthAccount: { organizationUuid: "legacy-org" } }),
		};
		const reads = [];
		const got = resolveFileOAuth((path) => {
			reads.push(path);
			return files[path];
		}, { HOME: home, CLAUDE_SECURESTORAGE_CONFIG_DIR: accountStore });
		assert.deepEqual(got, { accessToken: "selected-tok", organizationUuid: "legacy-org" });
		assert.deepEqual(reads, [join(accountStore, ".credentials.json"), join(accountStore, ".claude.json"), join(home, ".claude.json")]);
	});

	it("uses the NFC selector for credentials and the original config spelling for metadata", () => {
		const decomposed = "/cafe\u0301";
		const composed = resolve("/caf\u00e9");
		const credentialPath = join(composed, ".credentials.json");
		const metadataPath = join(resolve(decomposed), ".claude.json");
		const env = { HOME: home, CLAUDE_CONFIG_DIR: decomposed };
		const files = {
			[credentialPath]: JSON.stringify({ claudeAiOauth: { accessToken: "normalized-tok" } }),
			[metadataPath]: JSON.stringify({ oauthAccount: { organizationUuid: "normalized-org" } }),
		};
		const reads = [];
		const got = readClaudeOAuthSource((path) => files[path], env, {
			platform: "darwin",
			readKeychain: (service) => {
				reads.push(service);
				return { kind: "missing" };
			},
		});
		assert.deepEqual(got, { kind: "found", source: {
			accessToken: "normalized-tok", organizationUuid: "normalized-org", credentialDir: decomposed, credentialPath,
		} });
		assert.deepEqual(reads, ["Claude Code-credentials-a434c8fb"]);
		assert.deepEqual(credentialCandidatePaths(env), [credentialPath, join(composed, ".claude.json"), metadataPath]);
	});

	describe("normalizes the default credential directory when HOME is decomposed", () => {
		const decomposedHome = resolve("/ho\u0301me");
		const credentialPath = join(resolve("/h\u00f3me"), ".claude", ".credentials.json");
		const files = {
			[credentialPath]: JSON.stringify({ claudeAiOauth: { accessToken: "default-tok" } }),
			[join(decomposedHome, ".claude.json")]: JSON.stringify({ oauthAccount: { organizationUuid: "legacy-org" } }),
		};
		for (const [name, selectors] of [
			["with both selectors unset", {}],
			["with an empty secure-storage override", { CLAUDE_CONFIG_DIR: accountStore, CLAUDE_SECURESTORAGE_CONFIG_DIR: "" }],
		]) {
			it(name, () => {
				const got = resolveFileOAuth((path) => files[path], { HOME: decomposedHome, ...selectors });
				assert.deepEqual(got, { accessToken: "default-tok", organizationUuid: "legacy-org" });
			});
		}
	});

	it("uses the selected files when the macOS Keychain read fails", () => {
		const credentialPath = join(accountStore, ".credentials.json");
		const metadataPath = join(accountStore, ".claude.json");
		const env = { HOME: home, CLAUDE_CONFIG_DIR: accountStore };
		for (const keychain of [{ kind: "unavailable" }, { kind: "found", raw: "{ not json" }]) {
			const options = { platform: "darwin", readKeychain: () => keychain };
			const files = {
				[credentialPath]: JSON.stringify({ claudeAiOauth: { accessToken: "file-tok" } }),
				[metadataPath]: JSON.stringify({ oauthAccount: { organizationUuid: "file-org" } }),
				[join(homeStore, ".credentials.json")]: JSON.stringify({ claudeAiOauth: { accessToken: "default-tok" } }),
				[join(home, ".claude.json")]: JSON.stringify({ oauthAccount: { organizationUuid: "default-org" } }),
			};
			const result = readClaudeOAuthSource((path) => files[path], env, options);
			assert.equal(result.kind, "found", keychain.kind);
			assert.deepEqual(result.source, {
				accessToken: "file-tok", organizationUuid: "file-org", credentialDir: accountStore, credentialPath,
			}, keychain.kind);
			delete files[metadataPath];
			assert.deepEqual(readClaudeOAuthSource((path) => files[path], env, options), { kind: "keychain" }, keychain.kind);
			delete files[credentialPath];
			assert.deepEqual(readClaudeOAuthSource((path) => files[path], env, options), { kind: "keychain" }, keychain.kind);
		}
	});

	it("skips a corrupt file instead of letting it mask a later good one", () => {
		const files = {
			[join(homeStore, ".credentials.json")]: "{ not json",
			[join(homeStore, ".claude.json")]: JSON.stringify({
				claudeAiOauth: { accessToken: "tok" },
				oauthAccount: { organizationUuid: "org" },
			}),
		};
		const got = resolveFileOAuth((p) => files[p], { HOME: home });
		assert.deepEqual(got, { accessToken: "tok", organizationUuid: "org" });
	});

	it("returns undefined when either half is missing", () => {
		for (const [name, files] of [
			["token only", { [join(homeStore, ".credentials.json")]: JSON.stringify({ claudeAiOauth: { accessToken: "tok" } }) }],
			["organization only", { [join(home, ".claude.json")]: JSON.stringify({ oauthAccount: { organizationUuid: "org" } }) }],
			["empty", {}],
		]) {
			assert.equal(resolveFileOAuth((p) => files[p], { HOME: home }), undefined, name);
		}
	});

	it("probes ONLY the CLAUDE_CONFIG_DIR root when it is set (no HOME fallback)", () => {
		// A managed profile with a missing .credentials.json must NOT silently
		// borrow the default account's token — that is a confident, well-formed
		// answer for the wrong account.
		const configDir = resolve("/cfg");
		const paths = credentialCandidatePaths({ HOME: home, CLAUDE_CONFIG_DIR: configDir });
		assert.deepEqual(paths, [join(configDir, ".credentials.json"), join(configDir, ".claude.json")]);
	});

	it("reads alternate HOME metadata but never probes an alternate credential file", () => {
		const paths = credentialCandidatePaths({ HOME: home });
		assert.deepEqual(paths, [
			join(homeStore, ".credentials.json"),
			join(homeStore, ".claude.json"),
			join(home, ".claude.json"),
		]);
	});

	it("a managed profile missing its credentials resolves nothing rather than the default account", () => {
		const files = {
			// Default account fully present under HOME…
			[join(homeStore, ".credentials.json")]: JSON.stringify({ claudeAiOauth: { accessToken: "default-tok" } }),
			[join(home, ".claude.json")]: JSON.stringify({ oauthAccount: { organizationUuid: "default-org" } }),
		};
		// …but the selected profile dir is empty: no borrowing.
		const got = resolveFileOAuth((p) => files[p], { HOME: home, CLAUDE_CONFIG_DIR: accountStore });
		assert.equal(got, undefined);
	});
});

