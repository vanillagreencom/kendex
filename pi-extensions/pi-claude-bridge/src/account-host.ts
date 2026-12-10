// Reciprocal account-host service: a local /usage probe the companion account
// manager calls to read a profile's identity and usage figures under that
// profile's credential scope. Extracted from index.ts (pure move).

import { join } from "node:path";
import { claudeDirForProfile, classifyClaudeFailure, subscriberProfileEnv, type ClaudeAccountRoute, type ClaudeBridgeAccountHostV1 } from "./account-router.js";
import { preflightClaudeExecutable, resolveClaudeExecutable, spawnClaudeCodeWithDiagnostics } from "./claude-executable.js";
import { isolatedFromEnv, loadConfig } from "./config.js";
import { CLAUDE_BRIDGE_TOOL_ISOLATION, connectorsEnabledFor, denyAllToolsHook, settingSourcesForQuery } from "./connectors.js";
import { debug, makeCliDebugOptions } from "./debug.js";
import { sdkQueryFactory } from "./sdk-query.js";
import { readSettingsFiles } from "./package-config.js";
import type { Query, Settings, SettingSource } from "@anthropic-ai/claude-agent-sdk";

// Finish inside Pi's model picker deadline even when the SDK never settles.
const MODEL_PROBE_DEADLINE_MS = 3_000;

// Claude Code's model configuration reference lists these picker inputs.
// Loading a whole managed profile source would also apply its auth and endpoints.
const MODEL_ENV_KEYS = [
	"ANTHROPIC_MODEL", "ANTHROPIC_DEFAULT_MODEL",
	...["ANTHROPIC_CUSTOM_MODEL_OPTION", ...["FABLE", "OPUS", "SONNET", "HAIKU"].map((family) => `ANTHROPIC_DEFAULT_${family}_MODEL`)]
		.flatMap((model) => ["", "_NAME", "_DESCRIPTION", "_SUPPORTED_CAPABILITIES"].map((suffix) => model + suffix)),
];

function managedModelSettings(profile: ClaudeAccountRoute, cwd: string, sources: readonly SettingSource[]) {
	const env = subscriberProfileEnv(profile);
	let modelPicker: Settings["modelPicker"];
	const paths = {
		user: join(claudeDirForProfile(profile), "settings.json"),
		project: join(cwd, ".claude", "settings.json"),
		local: join(cwd, ".claude", "settings.local.json"),
	};
	for (const file of readSettingsFiles((["user", "project", "local"] as const)
		.filter((source) => sources.includes(source)).map((source) => paths[source]))) {
		if (file.kind === "malformed") throw new Error(`Cannot read Claude model settings from ${file.path}`);
		// Claude Code permits user modelPicker settings and ignores checkout ones.
		// Preserve that boundary when translating a profile into SDK flag settings.
		if (sources.includes("user") && file.path === paths.user) modelPicker = file.settings.modelPicker as Settings["modelPicker"];
		const configured = file.settings.env;
		if (!configured || typeof configured !== "object") continue;
		const values = configured as Record<string, unknown>;
		for (const key of MODEL_ENV_KEYS) {
			if (typeof values[key] === "string") env[key] = values[key];
		}
	}
	return { env, modelPicker };
}

export async function probeClaudeModels(input: {
	cwd: string;
	projectTrusted: boolean;
	profile?: ClaudeAccountRoute;
	signal: AbortSignal;
}) {
	input.signal.throwIfAborted();
	const config = loadConfig(input.cwd);
	const settings = config.provider ?? {};
	const sources = (settingSourcesForQuery(connectorsEnabledFor(config), settings.appendSystemPrompt !== false, settings.settingSources)
		?? ["user", "project", "local"]).filter((source) => source === "user" || (input.projectTrusted && !isolatedFromEnv()));
	const managed = input.profile && managedModelSettings(input.profile, input.cwd, sources);
	const env = managed?.env ?? process.env;
	const executable = resolveClaudeExecutable(settings.pathToClaudeCodeExecutable);
	if (executable) preflightClaudeExecutable(executable, input.cwd);
	const controller = new AbortController();
	const abort = () => controller.abort(input.signal.reason);
	input.signal.addEventListener("abort", abort, { once: true });
	const deadline = setTimeout(() => controller.abort(new Error("Claude model probe deadline")), MODEL_PROBE_DEADLINE_MS);
	const cancelled = new Promise<never>((_, reject) => {
		controller.signal.addEventListener("abort", () => reject(controller.signal.reason), { once: true });
	});
	let probe: Query | undefined;
	try {
		probe = sdkQueryFactory({
			// supportedModels() waits for SDK initialization. An empty input
			// stream starts the control channel without sending a model turn.
			prompt: (async function* () {})(),
			options: {
				cwd: input.cwd,
				abortController: controller,
				env: { ...env, ENABLE_CLAUDEAI_MCP_SERVERS: "0" },
				persistSession: false,
				settingSources: input.profile ? [] : sources,
				// Flag settings apply before startup hooks and override user/project settings.env.
				settings: {
					disableAllHooks: true,
					env: { ENABLE_CLAUDEAI_MCP_SERVERS: "0" },
					...(managed?.modelPicker === undefined ? {} : { modelPicker: managed.modelPicker }),
				},
				strictMcpConfig: true,
				tools: [],
				...(executable ? { pathToClaudeCodeExecutable: executable } : {}),
				spawnClaudeCodeProcess: spawnClaudeCodeWithDiagnostics,
			},
		});
		return await Promise.race([probe.supportedModels(), cancelled]);
	} finally {
		clearTimeout(deadline);
		input.signal.removeEventListener("abort", abort);
		probe?.close();
	}
}

/** Local /usage probe for the reciprocal account-host service: the companion
 *  account manager asks the bridge (the SDK owner) to read a profile's identity
 *  and usage figures under that profile's credential scope. */
// This is a published entry point (BRIDGE_ACCOUNT_HOST.probeProfile) and
// `signal` is optional, so a stalled child with no caller signal would hang the
// returned promise forever and leak the process. The internal deadline bounds
// every call; generous next to the in-query probe's 1.5s race because a cold
// child spawn is part of the budget here.
const ACCOUNT_PROBE_DEADLINE_MS = 10_000;

type UsageProbe = ReturnType<typeof sdkQueryFactory>;
type UsageChildInput = {
	cwd: string;
	env: NodeJS.ProcessEnv;
	configuredExecutable?: string;
	signal?: AbortSignal;
	deadlineMs?: number;
	purpose: "account-probe" | "credential-refresh";
};
type UsageChildResult<T> = { kind: "complete"; result: T } | { kind: "cancelled" | "timeout" };

async function runUsageChild<T>(input: UsageChildInput, consume: (probe: UsageProbe) => Promise<T>): Promise<UsageChildResult<T>> {
	if (input.signal?.aborted) return { kind: "cancelled" };
	const claudeExecutable = resolveClaudeExecutable(input.configuredExecutable);
	if (claudeExecutable) preflightClaudeExecutable(claudeExecutable, input.cwd);
	const refreshing = input.purpose === "credential-refresh";
	const probe = sdkQueryFactory({
		prompt: "/usage",
		options: {
			cwd: input.cwd,
			env: { ...input.env, ENABLE_CLAUDEAI_MCP_SERVERS: "0", DISABLE_AUTO_COMPACT: "1" },
			maxTurns: 1,
			permissionMode: "bypassPermissions",
			...CLAUDE_BRIDGE_TOOL_ISOLATION,
			hooks: { PreToolUse: [{ hooks: [denyAllToolsHook()] }] },
			...(claudeExecutable ? { pathToClaudeCodeExecutable: claudeExecutable } : {}),
			spawnClaudeCodeProcess: spawnClaudeCodeWithDiagnostics,
			...(refreshing ? { persistSession: false, strictMcpConfig: true, settingSources: [] } : makeCliDebugOptions(input.purpose)),
		},
	});
	let stop: (result: UsageChildResult<T>) => void;
	const stopped = new Promise<UsageChildResult<T>>((resolve) => { stop = resolve; });
	const onAbort = () => stop({ kind: "cancelled" });
	const timer = setTimeout(() => stop({ kind: "timeout" }), input.deadlineMs ?? ACCOUNT_PROBE_DEADLINE_MS);
	timer.unref?.();
	input.signal?.addEventListener("abort", onAbort, { once: true });
	if (input.signal?.aborted) onAbort();
	const consuming = consume(probe).then((result): UsageChildResult<T> => ({ kind: "complete", result }));
	try {
		const result = await Promise.race([stopped, consuming]);
		if (result.kind !== "complete") void probe.interrupt().catch(() => {});
		return result;
	} finally {
		clearTimeout(timer);
		input.signal?.removeEventListener("abort", onAbort);
		probe.close();
	}
}

type ProfileUsage = {
	identity?: { email?: string; organization?: string; subscriptionType?: string; authMethod?: string };
	usage?: unknown;
};

export async function probeClaudeAccountProfile(input: {
	profile: ClaudeAccountRoute;
	cwd: string;
	signal?: AbortSignal;
	/** Deadline override for tests; production callers use the default. */
	deadlineMs?: number;
}): Promise<ProfileUsage> {
	const config = loadConfig(input.cwd);
	const outcome = await runUsageChild({
		...input, purpose: "account-probe", env: subscriberProfileEnv(input.profile), configuredExecutable: config.provider?.pathToClaudeCodeExecutable,
	}, async (probe) => {
		let controls: Promise<ProfileUsage> | undefined;
		for await (const message of probe) {
			if (message.type === "system" && message.subtype === "init" && !controls) {
				controls = Promise.allSettled([
					probe.accountInfo(),
					probe.usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET(),
				]).then(([identityResult, usageResult]) => ({
					...(identityResult.status === "fulfilled" ? { identity: {
						email: identityResult.value.email,
						organization: identityResult.value.organization,
						subscriptionType: identityResult.value.subscriptionType,
					} } : {}),
					...(usageResult.status === "fulfilled" ? { usage: usageResult.value } : {}),
				}));
			}
		}
		return controls ? await controls : {};
	});
	if (outcome.kind === "timeout") debug(`account-probe: deadline expired for ${input.profile.label}; killed probe child`);
	return outcome.kind === "complete" ? outcome.result : {};
}

export type CredentialRefreshOutcome = "complete" | "launch-failed" | "timeout" | "cancelled";

export async function refreshConnectorCredentials(input: {
	cwd: string;
	childEnv: NodeJS.ProcessEnv;
	configuredExecutable?: string;
	credentialDir: string;
	signal: AbortSignal;
}): Promise<CredentialRefreshOutcome> {
	const { childEnv, credentialDir, ...launch } = input;
	const env = subscriberProfileEnv({ configDir: childEnv.CLAUDE_CONFIG_DIR }, childEnv);
	delete env.CLAUDE_CODE_OAUTH_TOKEN;
	env.CLAUDE_SECURESTORAGE_CONFIG_DIR = credentialDir;
	env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = "1";
	try {
		const outcome = await runUsageChild({ ...launch, env, purpose: "credential-refresh" }, async (probe) => {
			// The bundled CLI's /usage command can save its replacement token
			// after emitting the result. Wait for its iterator to finish.
			let rejected = false;
			try {
				for await (const message of probe) {
					if (message.type === "assistant" && message.error === "authentication_failed") rejected = true;
				}
			} catch (error) {
				if (!rejected && classifyClaudeFailure(error) !== "auth") throw error;
			}
		});
		return outcome.kind;
	} catch {
		// The caller still checks the stored credential. Child errors can
		// contain credentials or arbitrary stderr, so carry only the category.
		return input.signal.aborted ? "cancelled" : "launch-failed";
	}
}

export const BRIDGE_ACCOUNT_HOST: ClaudeBridgeAccountHostV1 = {
	version: 1,
	probeProfile: probeClaudeAccountProfile,
};
