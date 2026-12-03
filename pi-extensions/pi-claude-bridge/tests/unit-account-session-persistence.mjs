import { waitFor } from "./lib/wait-for.mjs";
/**
 * Account-scoped session persistence: the persisted bridge-session marker must
 * carry ONLY the opaque accountProfileId — config-dir paths are
 * account-identifying and travel with shared session archives, so the resolved
 * claudeConfigDir stays in memory and is re-derived through the router's
 * resolveProfile on restore (see PersistedBridgeSessionState in
 * session-persistence.ts).
 */
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createHash, randomUUID } from "node:crypto";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, afterEach, beforeEach, describe, it } from "node:test";
import { createSession } from "cc-session-io";

import { CLAUDE_ACCOUNT_ROUTER_SYMBOL } from "../src/account-router.ts";
import {
	__testGetBridgeIntegrityState,
	__testSetBridgeIntegrityState,
	setExtensionApi,
} from "../src/bridge-state.ts";
import {
	__testCancelAllScheduledSessionPersistence,
	restoreSharedSessionFromPi,
	schedulePersistSharedSession,
} from "../src/session-persistence.ts";
import { confinedTranscriptGrant, transcriptProject } from "../src/transcript-project.ts";
import { __testSetSdkQueryFactory, streamClaudeAgentSdk } from "../src/index.ts";
import { answerSdkQuery } from "./lib/fake-sdk-query.mjs";
import { piContext } from "./lib/transcript.mjs";

const root = mkdtempSync(join(tmpdir(), "claude-account-persistence-"));
const cwd = join(root, "project");
const profileDir = join(root, "profile-a");
const model = {
	id: "claude-haiku-4-5", name: "Claude Haiku", api: "claude-bridge", provider: "pi-claude", baseUrl: "claude-bridge",
	reasoning: true, input: ["text", "image"], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
	contextWindow: 200_000, maxTokens: 8192,
};

function setEnv(t, values) {
	for (const [name, value] of Object.entries(values)) {
		const previous = process.env[name];
		if (value === undefined) delete process.env[name];
		else process.env[name] = value;
		t.after(() => previous === undefined ? delete process.env[name] : process.env[name] = previous);
	}
}

function initCheckout(path) {
	const env = { ...process.env };
	for (const name of ["GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"]) delete env[name];
	execFileSync("git", ["-c", "gc.auto=0", "-c", "maintenance.auto=false", "init", "--quiet", path], { env });
}

/** The fingerprint the persist path records for `messages`, read back off the
 *  marker it appends, so a restore test builds its marker the way Pi does. */
async function persistedFingerprint(messages) {
	const entries = [];
	setExtensionApi({ appendEntry(type, data) { entries.push({ type, data }); } });
	__testSetBridgeIntegrityState({ sharedSession: { sessionId: "fingerprint-probe", cursor: messages.length, cwd } });
	schedulePersistSharedSession({ sessionManager: { buildSessionContext: () => ({ messages }), getSessionId: () => "pi-session" } });
	assert.equal(await waitFor(() => entries.length === 1), true, "fingerprint probe persisted");
	setExtensionApi(undefined);
	__testSetBridgeIntegrityState({ sharedSession: null });
	return entries[0].data.fingerprint;
}

beforeEach(() => {
	mkdirSync(cwd, { recursive: true });
	mkdirSync(profileDir, { recursive: true });
	__testCancelAllScheduledSessionPersistence();
	setExtensionApi(undefined);
	__testSetBridgeIntegrityState({ sharedSession: null, ui: null });
	delete globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
});

afterEach(() => {
	__testSetSdkQueryFactory();
	__testCancelAllScheduledSessionPersistence();
	setExtensionApi(undefined);
	__testSetBridgeIntegrityState({ sharedSession: null, ui: null });
	delete globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL];
});

after(() => rmSync(root, { recursive: true, force: true }));

describe("account-scoped session persistence", () => {
	it("uses legacy storage on an earlier launcher and requires the advertised grant", async (t) => {
		const agent = join(root, "legacy-agent");
		mkdirSync(agent);
		setEnv(t, {
			AGENT_RUNTIME_CONFINED: "1", CLAUDE_CONFIG_DIR: profileDir, CLAUDE_CODE_OAUTH_TOKEN: "test-token",
			PI_CODING_AGENT_DIR: agent, CLAUDE_BRIDGE_ISOLATED: "1",
			CLAUDE_CODE_PROJECT_DIR_NAME: undefined, KENDEX_PI_BRIDGE_TRANSCRIPT_PROTOCOL: undefined, KENDEX_PI_BRIDGE_TRANSCRIPT_GRANT: undefined,
		});
		const calls = [];
		__testSetSdkQueryFactory(({ options }) => {
			calls.push(options);
			return answerSdkQuery("legacy turn forwarded", randomUUID());
		});
		const context = piContext({ messages: [{ role: "user", content: "hello", timestamp: 1 }] });
		assert.equal(confinedTranscriptGrant(cwd, profileDir), undefined);
		const earlier = await streamClaudeAgentSdk(model, context, { cwd, sessionId: "legacy-launcher" }).result();
		assert.equal(earlier.content.find((block) => block.type === "text")?.text, "legacy turn forwarded");
		assert.equal(calls[0].env.CLAUDE_CODE_PROJECT_DIR_NAME, undefined);
		process.env.KENDEX_PI_BRIDGE_TRANSCRIPT_PROTOCOL = "1";
		assert.equal(confinedTranscriptGrant(cwd, profileDir), null);
		const current = await streamClaudeAgentSdk(model, context, { cwd, sessionId: "new-launcher" }).result();
		assert.match(current.errorMessage, /needs a transcript grant/);
		assert.equal(calls.length, 1);
	});

	it("resumes older Pi history through the provider in the owned checkout project", async (t) => {
		const work = join(realpathSync(root), "Work Trees", "cafe\u0301");
		const alias = join(realpathSync(root), "checkout link");
		const child = join(work, "delegated");
		mkdirSync(child, { recursive: true });
		initCheckout(work);
		symlinkSync(work, alias, "dir");
		const dir = join(root, "bin");
		mkdirSync(dir, { recursive: true });
		const cli = join(dir, "claude");
		const agentDir = join(root, "pi");
		mkdirSync(agentDir);
		writeFileSync(join(agentDir, "claude-bridge.json"), JSON.stringify({ provider: { pathToClaudeCodeExecutable: cli } }));
		const writeVersion = (version) => writeFileSync(cli, `#!/bin/sh\n[ "$1" = --version ] || exit 2\necho '${version} (Claude Code)'\n`, { mode: 0o755 });
		const seat = realpathSync(profileDir);
		const projectKey = createHash("sha256").update(work).digest("hex");
		const project = transcriptProject(work, seat, projectKey);
		mkdirSync(project, { recursive: true });
		const legacy = createSession({ sessionId: randomUUID(), projectPath: alias, claudeDir: seat });
		legacy.addUserMessage("legacy history");
		legacy.save();
		const legacyBytes = readFileSync(legacy.jsonlPath);
		const prior = [{ role: "user", content: "legacy history", timestamp: 1 }];
		const fingerprint = await persistedFingerprint(prior);
		const marker = {
			type: "custom", customType: "claude-bridge-session",
			data: { sessionId: legacy.sessionId, cwd: alias, piSessionId: "pi-session", cursor: 1, fingerprint },
		};
		setEnv(t, {
			AGENT_RUNTIME_CONFINED: "1", CLAUDE_CONFIG_DIR: seat, CLAUDE_CODE_OAUTH_TOKEN: "test-token",
			PI_CODING_AGENT_DIR: agentDir, CLAUDE_BRIDGE_ISOLATED: "1", KENDEX_PI_BRIDGE_TRANSCRIPT_PROTOCOL: "1",
			KENDEX_PI_BRIDGE_TRANSCRIPT_GRANT: JSON.stringify({ checkout: work, seat, project, physicalProject: project, projectKey, minimumClaudeVersion: "2.1.234" }),
		});
		const delegated = join(alias, "delegated");
		const manager = {
			getEntries: () => [marker], getSessionId: () => "pi-session", getCwd: () => alias,
			buildSessionContext: () => ({ messages: prior }),
		};
		restoreSharedSessionFromPi({ sessionManager: manager });
		assert.equal(__testGetBridgeIntegrityState().sharedSession, null);
		const grant = confinedTranscriptGrant(delegated, seat);
		assert.equal(grant?.project, project);
		assert.equal(grant?.cwd, child);
		const nested = join(child, "nested");
		initCheckout(nested);
		assert.equal(confinedTranscriptGrant(nested, seat), null);
		symlinkSync(dir, join(child, "escape"), "dir");
		assert.equal(confinedTranscriptGrant(join(child, "escape"), seat), null);
		const messages = [...prior, { role: "assistant", content: [{ type: "text", text: "old reply" }] }, { role: "user", content: "continue" }];
		const calls = [];
		__testSetSdkQueryFactory(({ options }) => {
			calls.push(options);
			return answerSdkQuery("forwarded", options.resume);
		});
		function request(sessionId) {
			return streamClaudeAgentSdk(model, piContext({ messages }), { sessionId, cwd: delegated });
		}
		const pidFile = join(dir, "version.pid");
		writeFileSync(cli, `#!/usr/bin/env node
const fs = require("node:fs");
process.on("SIGTERM", () => {});
fs.writeFileSync(${JSON.stringify(pidFile)}, String(process.pid));
setTimeout(() => process.exit(), 12_000);
`, { mode: 0o755 });
		let responsive = false;
		const heartbeat = setTimeout(() => { responsive = true; }, 50);
		const started = performance.now();
		const stalled = await request("stalled-claude").result();
		clearTimeout(heartbeat);
		assert.equal(responsive, true, "the provider leaves the event loop responsive");
		assert.ok(performance.now() - started < 10_000, "the wrapper's own exit must not hold the provider");
		assert.match(stalled.errorMessage, /Cannot read.*deadline after 5 seconds/);
		assert.equal(calls.length, 0);
		assert.deepEqual(readdirSync(project), []);
		const pid = Number(readFileSync(pidFile, "utf8"));
		assert.equal(await waitFor(() => {
			try { process.kill(pid, 0); return false; }
			catch (error) { return error.code === "ESRCH"; }
		}), true, "the version probe reaps the selected child");
		writeVersion("2.1.233");
		const refused = await request("old-claude").result();
		assert.equal(calls.length, 0);
		assert.deepEqual(readdirSync(project), []);
		assert.match(refused.errorMessage, /Claude Code 2\.1\.233 at .*\/bin\/claude does not support/);
		writeVersion("2.1.234");
		const response = await request("new-claude").result();
		assert.equal(response.content.find((block) => block.type === "text")?.text, "forwarded");
		assert.equal(calls.length, 1);
		const [{ cwd: sdkCwd, env, settings, resume, pathToClaudeCodeExecutable }] = calls;
		assert.equal(sdkCwd, child);
		assert.equal(pathToClaudeCodeExecutable, cli);
		assert.equal(env.CLAUDE_CONFIG_DIR, seat);
		assert.equal(env.CLAUDE_CODE_PROJECT_DIR_NAME, projectKey);
		assert.equal(settings.env.CLAUDE_CODE_PROJECT_DIR_NAME, projectKey);
		assert.ok(resume && resume !== legacy.sessionId);
		const owned = join(project, `${resume}.jsonl`);
		assert.ok(existsSync(owned), "the provider must import history in the owned project");
		const rows = readFileSync(owned, "utf8").trimEnd().split("\n").map(JSON.parse);
		assert.ok(rows.some((row) => JSON.stringify(row.message).includes("legacy history")));
		assert.ok(rows.every((row) => row.cwd === child));
		assert.deepEqual(readFileSync(legacy.jsonlPath), legacyBytes);
		marker.data.sessionId = resume;
		__testSetBridgeIntegrityState({ sharedSession: null });
		restoreSharedSessionFromPi({ sessionManager: manager });
		assert.equal(__testGetBridgeIntegrityState().sharedSession?.sessionId, resume);
	});

	it("persists only the opaque profile id, never the identifying config dir", async () => {
		const entries = [];
		setExtensionApi({ appendEntry(type, data) { entries.push({ type, data }); } });
		__testSetBridgeIntegrityState({
			sharedSession: {
				sessionId: "child-session",
				cursor: 1,
				cwd,
				accountProfileId: "profile-a",
				claudeConfigDir: profileDir,
			},
		});
		const messages = [{ role: "user", content: "hello", timestamp: 1 }];
		schedulePersistSharedSession({
			sessionManager: {
				buildSessionContext: () => ({ messages }),
				getSessionId: () => "pi-session",
			},
		});
		assert.equal(await waitFor(() => entries.length === 1), true, "session marker persisted");

		assert.equal(entries.length, 1);
		assert.equal(entries[0].type, "claude-bridge-session");
		assert.equal(entries[0].data.sessionId, "child-session");
		assert.equal(entries[0].data.accountProfileId, "profile-a");
		assert.equal(entries[0].data.piSessionId, "pi-session");
		// The privacy invariant this file exists for: nothing but the type
		// system otherwise stops the resolved config-dir path from being written.
		assert.equal("claudeConfigDir" in entries[0].data, false);
	});

	it("re-resolves an opaque persisted profile through the account router", async () => {
		const messages = [{ role: "user", content: "hello", timestamp: 1 }];
		const fingerprint = await persistedFingerprint(messages);
		const child = createSession({ projectPath: cwd, claudeDir: profileDir });
		child.addUserMessage("hello");
		child.save();
		const resolved = [];
		globalThis[CLAUDE_ACCOUNT_ROUTER_SYMBOL] = {
			version: 1,
			resolveProfile(profileId) {
				resolved.push(profileId);
				return { profileId: "profile-a", configDir: profileDir };
			},
		};
		const marker = {
			type: "custom",
			customType: "claude-bridge-session",
			data: {
				sessionId: child.sessionId,
				cursor: 1,
				cwd,
				accountProfileId: "profile-a",
				fingerprint,
				piSessionId: "pi-session",
				updatedAt: new Date().toISOString(),
			},
		};

		restoreSharedSessionFromPi({
			cwd,
			sessionManager: {
				getEntries: () => [marker],
				getSessionId: () => "pi-session",
				getCwd: () => cwd,
				buildSessionContext: () => ({ messages }),
			},
		});

		assert.deepEqual(resolved, ["profile-a"]);
		assert.deepEqual(__testGetBridgeIntegrityState().sharedSession, {
			sessionId: child.sessionId,
			cursor: 1,
			cwd,
			accountProfileId: "profile-a",
			claudeConfigDir: profileDir,
		});
	});
});
