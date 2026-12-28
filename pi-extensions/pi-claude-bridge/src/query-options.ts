// Pure assembly of the Claude Agent SDK query options for one bridge query.
// Extracted from index.ts (pure move): no closures — reads config, env, and
// the provided context only.

import { type Model } from "@earendil-works/pi-ai";
import { type McpSdkServerConfigWithInstance, type query, type EffortLevel, type SettingSource } from "@anthropic-ai/claude-agent-sdk";
import { subscriberProfileEnv, type ClaudeAccountRoute } from "./account-router.js";
import { extractAgentsAppend } from "./agents-md.js";
import { spawnClaudeCodeWithDiagnostics } from "./claude-executable.js";
import { normalizeEffortLevel, type Config } from "./config.js";
import { calendarAllowlistMatcher, connectorQueryOptions, connectorWriteModeFor, connectorsEnabledFor, settingSourcesForQuery } from "./connectors.js";
import { accountDefaultConnectorQueryScope, type ConnectorQueryScope } from "./connector-runtime.js";
import { PROVIDER_ID } from "./convert.js";
import { makeCliDebugOptions } from "./debug.js";
import { buildPromptContextAppend } from "./prompt-context.js";
import { extractSkillsBlock, MCP_SERVER_NAME } from "./skills.js";

// --- Effort level mapping ---
// Pi reasoning levels → CC SDK effort levels

const REASONING_TO_EFFORT: Record<string, EffortLevel> = {
	minimal: "low", low: "low", medium: "medium", high: "high", xhigh: "max", max: "max",
};

function normalizeEffortOverrideModelKey(value: string): string {
	const key = value.trim().toLowerCase();
	return key.startsWith(`${PROVIDER_ID}/`) ? key.slice(PROVIDER_ID.length + 1) : key;
}

export function resolveConfiguredEffort(
	modelId: string,
	reasoningEffort: EffortLevel | undefined,
	providerConfig?: Config["provider"],
): EffortLevel | undefined {
	const target = normalizeEffortOverrideModelKey(modelId);
	for (const [key, rawEffort] of Object.entries(providerConfig?.modelEffortOverrides ?? {})) {
		const normalizedKey = normalizeEffortOverrideModelKey(key);
		if (normalizedKey !== "*" && normalizedKey !== target) continue;
		const effort = normalizeEffortLevel(rawEffort) as EffortLevel | undefined;
		if (effort) return effort;
	}
	return (normalizeEffortLevel(providerConfig?.forceEffort) as EffortLevel | undefined) ?? reasoningEffort;
}

export interface BuildClaudeQueryOptionsInput {
	cwd: string;
	/** The model this attempt actually runs (router may substitute). */
	queryModel: Model<any>;
	account?: ClaudeAccountRoute;
	/** Child identity captured when the provider schedules connector inventory. */
	childEnv?: NodeJS.ProcessEnv;
	bridgeConfig: Config;
	systemPrompt?: string;
	/** Pi reasoning level from the stream options, if any. */
	reasoning?: string;
	persistSession?: boolean;
	connectorScope?: ConnectorQueryScope;
	mcpServers?: Record<string, McpSdkServerConfigWithInstance>;
	claudeExecutable?: string;
}

type QueryOptions = NonNullable<Parameters<typeof query>[0]["options"]>;
type ScopedQueryOptions = {
	queryOptions: QueryOptions;
	enableCloudMcp: boolean;
	strictMcpConfigEnabled: boolean;
};

export interface BuiltClaudeQueryOptions extends ScopedQueryOptions {
	withConnectorScope?: (scope: ConnectorQueryScope) => ScopedQueryOptions;
	/** Whether pi's tools reached the child on the bridged custom-tools server. */
	bridgedToolsPresent: boolean;
	// Diagnostics-ish bits the caller's debug line reports.
	appendSystemPrompt: boolean;
	promptContextLabels: string[];
	effort?: EffortLevel;
}

function nativeCloudMcpOptions(enableCloudMcp: boolean, appendSystemPrompt: boolean, providerSettings: NonNullable<Config["provider"]>) {
	// Selecting filesystem settings sources alone cannot exclude MCP servers
	// from ~/.claude.json. Strict MCP limits the child to its declarations.
	const strictMcpConfigEnabled = !enableCloudMcp || (!appendSystemPrompt && providerSettings.strictMcpConfig !== false);
	// Filesystem settings.env can replace the inherited value. SDK settings
	// maps to --settings, above user/project/local settings.
	const settings = !enableCloudMcp || providerSettings.fastMode ? {
		...(!enableCloudMcp ? { env: { ENABLE_CLAUDEAI_MCP_SERVERS: "0" } } : {}),
		...(providerSettings.fastMode ? { fastMode: true } : {}),
	} : undefined;
	return { strictMcpConfigEnabled, settings };
}

export function buildClaudeQueryOptions(input: BuildClaudeQueryOptionsInput): BuiltClaudeQueryOptions {
	const { cwd, queryModel, account, bridgeConfig, systemPrompt, reasoning, mcpServers, claudeExecutable } = input;
	const providerSettings = bridgeConfig.provider ?? {};
	const connectorsEnabled = connectorsEnabledFor(bridgeConfig);
	// Connector WRITE control: read-only by default (writes denied); the one-shot
	// approved-write executor sets CLAUDE_BRIDGE_CONNECTOR_WRITE=allow / config.
	const connectorWriteMode = connectorWriteModeFor(bridgeConfig);
	// Whether pi's tools reached the child on this request, for the caller's
	// report. It grants no permission: the tool isolation is the same either way
	// (see toolIsolationForQuery).
	const bridgedToolsPresent = Boolean(mcpServers?.[MCP_SERVER_NAME]);
	const appendSystemPrompt = providerSettings.appendSystemPrompt !== false;
	// Scoping connector declarations must not change which CLAUDE.md or
	// settings the account's provider configuration loads.
	const settingSources: SettingSource[] | undefined = settingSourcesForQuery(
		connectorsEnabled, appendSystemPrompt, providerSettings.settingSources);
	const agentsAppend = appendSystemPrompt ? extractAgentsAppend(settingSources) : undefined;
	const skillsAppend = appendSystemPrompt ? extractSkillsBlock(systemPrompt) : undefined;
	const promptContextAppend = buildPromptContextAppend(systemPrompt, cwd, bridgeConfig.promptContext ?? {});
	const appendParts = [agentsAppend, skillsAppend, promptContextAppend.text].filter((part): part is string => Boolean(part));
	const systemPromptAppend = appendParts.length > 0 ? appendParts.join("\n\n") : undefined;

	// Prefer the model's own thinkingLevelMap when present (pi-ai 0.72+ ships
	// per-model overrides — e.g. opus-4-7 wants xhigh→xhigh, not xhigh→max).
	// Fall back to our generic table for older pi-ai or unmapped levels.
	const requestedEffort = reasoning
		? ((queryModel as any).thinkingLevelMap?.[reasoning] as EffortLevel | undefined)
			?? REASONING_TO_EFFORT[reasoning]
		: undefined;
	const effort = resolveConfiguredEffort(queryModel.id, requestedEffort, providerSettings);

	const extraArgs: Record<string, string | null> = {};
	// Opus 4.7 defaults thinking.display to "omitted" (empty thinking text in stream).
	// Force summarized so thinking_delta events arrive.
	// Deliberately the raw flag, NOT the typed `thinking` option: every non-disabled
	// ThinkingConfig also emits `--thinking adaptive` or `--max-thinking-tokens`
	// (verified in sdk.mjs flag mapping), so the typed form cannot set display
	// without overriding the model's thinking mode alongside our `--effort`.
	if (effort) extraArgs["thinking-display"] = "summarized";
	// Suppress claude.ai cloud MCP servers (Figma/Canva/etc. auto-discovered via OAuth
	// when the user is logged into Anthropic). Keep the environment gate as well
	// as strict MCP; selecting filesystem settings sources alone does not block them.
	// The native CC binary gates them on env var ENABLE_CLAUDEAI_MCP_SERVERS: setting it
	// to "0"/"false"/"no"/"off" makes the loader return early before any cloud fetch.
	// DISABLE_AUTO_COMPACT=1: pi owns context-management and propagates its own
	// /compact via session_compact (see handler in the extension entry). Letting CC
	// also autocompact would double-flush the prompt cache and races pi's
		// threshold with CC's, including CC's anti-thrashing guard.
	// Manual /compact in CC still works (we never invoke it).
	const childEnv = {
		...(input.childEnv ?? (account ? subscriberProfileEnv(account) : process.env)),
		DISABLE_AUTO_COMPACT: "1",
	};
	const commonOptions: QueryOptions = {
		cwd,
		model: queryModel.id,
		permissionMode: "bypassPermissions",
		includePartialMessages: true,
		...(input.persistSession === false ? { persistSession: false } : {}),
		systemPrompt: {
			type: "preset", preset: "claude_code",
			append: systemPromptAppend ? systemPromptAppend : undefined,
		},
		extraArgs,
		...(effort ? { effort } : {}),
		...(settingSources ? { settingSources } : {}),
		...(claudeExecutable ? { pathToClaudeCodeExecutable: claudeExecutable } : {}),
		spawnClaudeCodeProcess: spawnClaudeCodeWithDiagnostics,
		...makeCliDebugOptions("provider"),
	};
	// Compose from an unscoped base. A replay must not keep stale declarations,
	// discovery flags or hooks from the first child.
	const withConnectorScope = ({ enableCloudMcp, nativeCloudDiscovery, connectorServers, requiredServer }: ConnectorQueryScope): ScopedQueryOptions => {
		const { strictMcpConfigEnabled, settings } = nativeCloudMcpOptions(nativeCloudDiscovery, appendSystemPrompt, providerSettings);
		return {
			enableCloudMcp,
			strictMcpConfigEnabled,
			queryOptions: {
				...commonOptions,
				env: { ...childEnv, ENABLE_CLAUDEAI_MCP_SERVERS: nativeCloudDiscovery ? "1" : "0" },
				...connectorQueryOptions(enableCloudMcp, connectorWriteMode),
				...(requiredServer?.calendarIds === undefined ? {} : {
					hooks: { PreToolUse: [calendarAllowlistMatcher(requiredServer.toolNamespace, requiredServer.calendarIds)] },
				}),
				...(settings ? { settings } : {}),
				...(strictMcpConfigEnabled ? { strictMcpConfig: true } : {}),
				...(mcpServers || Object.keys(connectorServers).length > 0
					? { mcpServers: { ...(mcpServers ?? {}), ...connectorServers } as QueryOptions["mcpServers"] }
					: {}),
			},
		};
	};

	return {
		...withConnectorScope(input.connectorScope ?? accountDefaultConnectorQueryScope(connectorsEnabled, childEnv)),
		// Only a fresh turn can enable connectors after settings sources were
		// selected with connectors off.
		...(connectorsEnabled ? { withConnectorScope } : {}),
		bridgedToolsPresent,
		appendSystemPrompt,
		promptContextLabels: promptContextAppend.labels,
		...(effort ? { effort } : {}),
	};
}
