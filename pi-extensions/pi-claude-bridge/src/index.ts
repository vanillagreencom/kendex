import { AsyncResource } from "node:async_hooks";
import { randomUUID } from "node:crypto";
import { type AssistantMessage, type AssistantMessageEventStream, type Context, type Model, type Provider, type SimpleStreamOptions, type Tool } from "@earendil-works/pi-ai";
import * as piAi from "@earendil-works/pi-ai";
import { type ExtensionAPI, type ExtensionContext } from "@earendil-works/pi-coding-agent";
import { type McpSdkServerConfigWithInstance, type SDKUserMessage } from "@anthropic-ai/claude-agent-sdk";
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import type { Base64ImageSource, ContentBlockParam, MessageParam } from "@anthropic-ai/sdk/resources";
import { PROVIDER_ID, messageContentToText } from "./convert.js";
import { MODELS, currentBridgeModels, modelDisplayName, withBridgeModels, type BridgeModelMetadata } from "./models.js";
import { MCP_SERVER_NAME, MCP_TOOL_PREFIX } from "./skills.js";
import { extractAllToolResults as _extractAllToolResults, type McpResult } from "./extract-tool-results.js";
import { QueryContext, ctx, deleteQueryLane, drainPendingToolCalls, drainStrandedToolCalls, stackDepth, pushContext, failedTurnOutput, summarizeDroppedUserMessages, takeQueuedOrParkedResult, takeUnknownModelNotice, toolCallDrainCause, type DeferredUserMessage, type QueryRestartRequest } from "./query-state.js";
import { abortSdkQuery, closeSdkQuery, teardownQuery } from "./query-teardown.js";
import { loadConfig, recordProjectTrust, registerExternalConfigResolver, type Config } from "./config.js";
import { installSettingsCacheRefresh } from "./package-config.js";
import { hasClaudeCredentials } from "./auth-presence.js";
import { NATIVE_PROVIDER_UNSUPPORTED_MESSAGE, buildNativeProvider, supportsNativeProvider } from "./native-provider.js";
import { jsonSchemaToZodShape } from "./typebox-to-zod.js";
// Re-exported from the extension entry point ON PURPOSE. Consuming apps
// regenerate their vendored package.json with a CLOSED exports map
// ({".": "./bundle/index.js"}), which makes Node reject BOTH a subpath import
// and a deep path into the package (ERR_PACKAGE_PATH_NOT_EXPORTED) — verified.
// So the ./connector-inventory entry point alone does not reach them. Naming
// these here puts them in bundle/index.js's own export list, which is the one
// path their existing manifest already allows, and incidentally keeps esbuild
// from tree-shaking helpers index.ts never calls itself.
export {
	connectorProxyUrl,
	connectorServerName,
	connectorServerNamespace,
	connectorsListUrl,
	credentialCandidatePaths,
	listAccountConnectors,
	resolveClaudeOAuth,
	type ClaudeOAuthCredentials,
	type ConnectorEntry,
	type ConnectorInventory,
} from "./connector-inventory.js";
export { connectorCachePath, connectorCacheScopeKey, readCachedConnectors, scopeKeyFor, writeCachedConnectors } from "./connector-cache.js";
export { connectorServersSnapshot, primeConnectorServers, setSessionConnectorScope, type RequiredConnectorCause, type SessionConnectorScope } from "./connector-runtime.js";
import { debug, describeBlocks, describePrompt, diagDump, makeCliDebugOptions, moduleInstanceId } from "./debug.js";
import { preflightClaudeExecutable, resolveClaudeExecutable } from "./claude-executable.js";
import { appendIntegrityEntry, argKeys, deleteSharedSessionLane, getRequestOwner, getSharedSession, hasLiveLaneOwner, markSessionForRebuild, recordRequestOwner, recordStartedLane, reportToolResultMismatch, retainSessionOwner, runWithSessionOwner, safeNotify, safeToolCallSummary, setSharedSession, takeStartedLane, type SessionState } from "./bridge-state.js";
import { connectorsEnabledFor, isChildExecutedTool } from "./connectors.js";
import { captureConnectorInventorySource, prepareConnectorInventory, primeConnectorServers, RequiredConnectorUnavailable, resolveConnectorQueryScope, sessionConnectorScope, setSessionConnectorScope, type ConnectorInventoryRead, type ConnectorQueryScope } from "./connector-runtime.js";
import { cancelScheduledSessionPersistence, conversationFingerprint, restoreSharedSessionFromPi, schedulePersistSharedSession, syncSharedSession, trailingUserRunStart } from "./session-persistence.js";
import { getClaudeDir } from "cc-session-io";
import { STREAM_IDLE_BACKOFF_HINT_MS, activeStreamIdleWatchdogs, buildStreamIdleTimeoutErrorMessage, createStreamIdleWatchdog, formatDurationShort, streamIdleTimeoutMsFromEnv } from "./stream-idle-watchdog.js";
import { RATE_LIMIT_TOKEN, formatResetTimestamp } from "./rate-limit.js";
import { mapToolArgs } from "./tool-mapping.js";
import { endCurrentStream, finalizeCurrentStream, finalizeToolUseTurnFromMcpInvocation, scheduleToolUseTurnEnd, updateTurnOutputModel } from "./assistant-stream.js";
import {
	accountSessionScope,
	classifyClaudeFailure,
	CLAUDE_BRIDGE_ACCOUNT_HOST_SYMBOL,
	rateLimitResetFromInfo,
	rateLimitResetMs,
	rateLimitTypeFromInfo,
	resolveClaudeAccountRouter,
	RetryEventBuffer,
	safeRouterCall,
	subscriberProfileEnv,
	type ClaudeAccountRoute,
	type ClaudeAccountRouterV1,
} from "./account-router.js";
import { BRIDGE_ACCOUNT_HOST, probeClaudeModels, refreshConnectorCredentials } from "./account-host.js";
import { BRIDGE_BILLING_IDENTITY, CLAUDE_BILLING_IDENTITY_SYMBOL, beginBillingIdentityAttempt, deleteBillingIdentityLane } from "./billing-identity.js";
import { registerBridgeCommands } from "./bridge-commands.js";
import { consumeQuery, emitRateLimitEvent, type ClaudeAttemptFailure, type ConsumeQueryResult } from "./consume-query.js";
import { buildClaudeQueryOptions } from "./query-options.js";
import { sdkQueryFactory } from "./sdk-query.js";
import { currentRequestLaneId, runInRequestLane } from "./request-lane.js";

// Re-exports: the module decomposition must not change the bundle entry's
// public surface — unit tests and downstream consumers import these from
// bundle/index.js.
export { probeClaudeAccountProfile } from "./account-host.js";
export { __testSetSdkQueryFactory } from "./sdk-query.js";
export { resolveConfiguredEffort } from "./query-options.js";
export { classifyClaudeExecutableBytes, preflightClaudeExecutable, resolveClaudeExecutable, spawnClaudeCodeWithDiagnostics, wrapClaudeSpawnErrorForSdk, type ClaudeExecutableFileType, type ClaudeExecutablePreflightResult } from "./claude-executable.js";
export { __testGetBridgeIntegrityState, __testSetBridgeIntegrityState, INTEGRITY_CUSTOM_TYPE, appendIntegrityEntry, reportToolResultMismatch } from "./bridge-state.js";
export { CONNECTOR_CALL_CUSTOM_TYPE, connectorResultByteSize, flushConnectorCallAudit, recordConnectorCallResult, setConnectorCallAuditSink, type ConnectorCallAuditData, type ConnectorCallAuditSink, type ConnectorCallOutcome } from "./connector-audit.js";
export { ALWAYS_DENIED_BUILTIN_TOOLS, CLAUDE_AI_CONNECTOR_TOOL_PATTERNS, connectorMcpServers, connectorDeclarationsDisabled, CLAUDE_BRIDGE_TOOL_ISOLATION, CONNECTOR_DISCOVERY_TOOLS, CONNECTOR_WRITE_TOOLS, DISALLOWED_BUILTIN_TOOLS, SUBSTITUTED_BUILTIN_TOOLS, connectorBuiltinAllowlistHook, connectorQueryOptions, connectorWriteDenyHook, connectorWriteModeFor, connectorWriteModeFromEnv, connectorsEnabledFor, connectorsEnabledFromEnv, denyAllToolsHook, isAllowlistedConnectorSessionTool, isChildExecutedTool, isChildInternalTool, isConnectorTool, isConnectorWriteTool, settingSourcesForQuery, toolIsolationForQuery } from "./connectors.js";
export { cancelScheduledSessionPersistence, conversationFingerprint, conversationFingerprintsMatch, planIncrementalPromptBatch, restoreSharedSessionFromPi, shouldRestorePersistedBridgeEntry } from "./session-persistence.js";
export { NATIVE_PROVIDER_UNSUPPORTED_MESSAGE, buildNativeProvider, claudeAuthSourceLabel, supportsNativeProvider } from "./native-provider.js";
export { DEFAULT_STREAM_IDLE_TIMEOUT_MS, STREAM_IDLE_BACKOFF_HINT_MS, STREAM_IDLE_TIMEOUT_ENV, buildStreamIdleTimeoutErrorMessage, createStreamIdleWatchdog, streamIdleTimeoutMsFromEnv, type StreamIdleTimeoutInfo, type StreamIdleWatchdog, type StreamIdleWatchdogState } from "./stream-idle-watchdog.js";
export { ALLOWED_RATE_LIMIT_WARNING_UTILIZATION_THRESHOLD, formatAllowedRateLimitWarning, formatResetTimestamp, isUsageLimitMessage, normalizeRateLimitUtilization, resetTimestampMs, uniqueNonEmptyLines } from "./rate-limit.js";
export { isPiDispatchable, mapToolName } from "./tool-mapping.js";
export { cancelScheduledToolUseEnd, endToolUseTurn, finalizeToolUseTurnFromMcpInvocation, noteChildExecutedToolResults, processAssistantMessage, processStreamEvent, reapStaleQueuedResults, scheduleToolUseTurnEnd } from "./assistant-stream.js";
export {
	accountSessionScope,
	claudeDirForProfile,
	classifyClaudeFailure,
	CLAUDE_ACCOUNT_ROUTER_SYMBOL,
	CLAUDE_BRIDGE_ACCOUNT_HOST_SYMBOL,
	commitsVisibleOutput,
	rateLimitResetFromInfo,
	rateLimitResetMs,
	rateLimitTypeFromInfo,
	RetryEventBuffer,
	subscriberProfileEnv,
	type ClaudeAccountFailureKind,
	type ClaudeAccountRoute,
	type ClaudeAccountRouterV1,
	type ClaudeBridgeAccountHostV1,
} from "./account-router.js";

// Compat (#2): use factory if available (pi-ai ≥0.66), else fall back to constructor (gsd-pi etc.)
const _piAi = piAi as any;
const newAssistantMessageEventStream: () => AssistantMessageEventStream =
	typeof _piAi.createAssistantMessageEventStream === "function"
		? _piAi.createAssistantMessageEventStream
		: () => new _piAi.AssistantMessageEventStream();
// Read off the host namespace, never named-imported: the bundle externalizes
// pi-ai, so a named import of an export a pre-0.86 host lacks fails module
// linking and takes the whole extension down before anything can report it.
// supportsNativeProvider is the check that reports it instead, and refuses to
// register the provider when either is missing.
const getCurrentTools = (messages: Context["messages"]): Tool[] => _piAi.getCurrentTools(messages);
const getCurrentSystemPrompt = (messages: Context["messages"]): string => _piAi.getCurrentSystemPrompt(messages);

// --- Constants ---

// Two process-global tokens govern provider registration across module reloads.
// Extensions like pi-subagents spawn a subagent that loads THIS module again as
// a fresh (non-primary) instance. Two failure modes must be prevented:
//   (1) a subagent's registerProvider() overwriting the parent's `streamSimple`
//       in the shared ModelRegistry — the parent would then deliver tool results
//       through the subagent's empty-state streamSimple and break tool pairing;
//   (2) a subagent STEALING registration ownership: if the parent loaded
//       uncredentialed and the user logged in mid-session, a later subagent load
//       would see credentialed + no-owner and claim ownership + register ITS
//       streamSimple, split-braining the shared session/ctx.
//
// PRIMARY_INSTANCE_KEY — claimed UNCONDITIONALLY (regardless of credentials) by
// the first-loaded module instance. ONLY the primary instance may ever
// register, unregister, or claim the stream guard. Non-primary instances
// (subagents) always no-op. This is the authority token; it closes (2).
//
// ACTIVE_STREAM_SIMPLE_KEY — holds the registered instance's `streamSimple`.
// Only the primary claims it, and only while a registration is live. It doubles
// as the "already registered" flag (guard === our streamSimple) and the routing
// target for reentrant subagent calls; it closes (1).
//
// The last live registration releases both tokens on session teardown.
// See applyProviderRegistration for the native (pi >=0.81) upsert flow.
const PRIMARY_INSTANCE_KEY = Symbol.for("claude-bridge:primaryInstance");
const ACTIVE_STREAM_SIMPLE_KEY = Symbol.for("claude-bridge:activeStreamSimple");
// Deliberately NOT Symbol.for: rotation state rides options between the retry
// re-entry and the original call within ONE module instance only.
const ROTATION_STATE_KEY = Symbol("claude-bridge:rotationState");
// Same scope: the restart re-entry hands its replacement query the request it
// carries, and an account retry of that query passes it on with the options.
const HISTORY_RESTART_KEY = Symbol("claude-bridge:historyRestart");

/** Hard cap on account-rotation attempts per request (CHANGELOG 3.0.0). */
const MAX_ROTATION_ATTEMPTS = 16;

interface RotationRequestState {
	excludedProfileIds: Set<string>;
	attempts: number;
	/** Model id already announced via toast for this request, so up to
	 *  MAX_ROTATION_ATTEMPTS don't repeat an identical switch notice. */
	announcedModelId?: string;
}

/** What a history-restart replacement query sends beside Pi's history. */
interface HistoryRestartState {
	/** The user input it answers, without the notice: the unanswered request,
	 *  its captured steers and the callback's own user run. A restart of the
	 *  replacement carries this, not its whole prompt. */
	request: Context["messages"];
	/** Messages Pi holds; the cursor indexes Pi's array, so the messages the
	 *  replacement adds must never advance it. */
	piMessageCount: number;
}

export type ClaudeBridgeStreamOptions = SimpleStreamOptions & {
	/**
	 * Pass false to start a fresh Claude Code session with only the pending
	 * user messages. The bridge skips history import and Claude Code saves no
	 * session for this turn. Deferred steers require a resumable session.
	 * Omission keeps the SDK default. A later persistent turn can save text
	 * the caller includes again in its transcript.
	 */
	persistSession?: boolean;
};

type BridgeStreamOptions = ClaudeBridgeStreamOptions & {
	[ROTATION_STATE_KEY]?: RotationRequestState;
	[HISTORY_RESTART_KEY]?: HistoryRestartState;
};

const activeTurns = new WeakMap<QueryContext, { nonPersistent: boolean; abort: () => void; teardownDone: Promise<void> }>();
const NON_PERSISTENT_STEER_ERROR = "Claude bridge cannot steer a turn with session persistence disabled. Submit a new request.";

// Pi doesn't pass tool results directly — it appends them to the context and calls
// the provider again. Thin wrapper over extract-tool-results.js that adds per-turn
// debug logging at the extraction boundary.
function extractAllToolResults(context: Context): McpResult[] {
	const { results, stopIdx } = _extractAllToolResults(context.messages as unknown as Array<{ role: string; [key: string]: unknown }>);
	debug(`extractAllToolResults: ${results.length} results from ${context.messages.length} msgs, stopped at index ${stopIdx}`);
	debug(`extractAllToolResults: all msg roles:`, () => context.messages.map((m, i) => `[${i}]${m.role}`).join(" "));
	for (let r = 0; r < results.length; r++) {
		debug(`extractAllToolResults: result[${r}] id=${results[r].toolCallId}${results[r].isError ? " ERROR" : ""}`, describeBlocks(results[r].content));
	}
	return results;
}

/** Combine one or more consecutive user messages into a single SDK prompt.
 *
 *  Representation divergence, accepted on purpose: this MERGES N pi user
 *  messages into ONE Claude user record ("\n\n"-joined), while a REBUILD
 *  (convertPiMessages in convert.ts) imports the same pi history as N separate
 *  user records. Streaming N SDKUserMessages instead would collapse N pi turns
 *  into one Pi reply with double-counted usage, so the join stays. The merged
 *  form is only ever a query's live prompt — it is never re-imported, so the
 *  two representations never meet in one session file. */
function extractUserPrompt(messages: Context["messages"]): string | null {
	if (messages.length === 0 || messages.some((message) => message.role !== "user")) return null;
	return messages.map((message) =>
		typeof message.content === "string" ? message.content : messageContentToText(message.content) || "",
	).join("\n\n");
}

/** Combine consecutive user messages as ContentBlockParam[] while preserving images.
 *  Returns null if no images — caller should fall back to the string prompt.
 *  Same N-into-1 merge as extractUserPrompt (see its comment for why). */
function extractUserPromptBlocks(messages: Context["messages"]): ContentBlockParam[] | null {
	if (messages.length === 0 || messages.some((message) => message.role !== "user")) return null;

	let hasImage = false;
	const blocks: ContentBlockParam[] = [];
	for (let messageIndex = 0; messageIndex < messages.length; messageIndex++) {
		const content = messages[messageIndex].content;
		if (messageIndex > 0) blocks.push({ type: "text", text: "\n\n" });
		if (typeof content === "string") {
			if (content) blocks.push({ type: "text", text: content });
			continue;
		}
		if (!Array.isArray(content)) {
			debug(`extractUserPromptBlocks: content is ${typeof content}`);
			continue;
		}
		debug("extractUserPromptBlocks:", describeBlocks(content));
		for (const block of content) {
			if (block.type === "text" && block.text) {
				blocks.push({ type: "text", text: block.text });
			} else if (block.type === "image") {
				debug(() => `image block: mimeType=${(block as any).mimeType}, data length=${((block as any).data ?? "").length}, keys=${Object.keys(block).join(",")}`);
				if (!(block as any).data || !(block as any).mimeType) {
					debug(`image block missing data or mimeType, skipping`);
					continue;
				}
				hasImage = true;
				blocks.push({
					type: "image",
					source: { type: "base64", media_type: block.mimeType as Base64ImageSource["media_type"], data: block.data },
				});
			}
		}
	}
	return hasImage ? blocks : null;
}

export interface DeferredUserReplayPlan {
	// Index where the trailing consecutive user run begins (=== messages.length
	// when the context doesn't end in a user message; never below the caller's
	// capturedThrough bound).
	runStart: number;
	userMessageCount: number;
	// All trailing user messages combined into one replay prompt, or null when
	// there is nothing usable to replay (no trailing users, or all-empty text
	// with no image blocks).
	prompt: string | null;
	// Present when the run carries image blocks — the replay must send these
	// (via wrapPromptStream) or the images are silently lost.
	blocks: ContentBlockParam[] | null;
}

/** Plan replay of user messages pi injected mid-query (steer drain, followUp).
 *  Captures the ENTIRE trailing consecutive user run, not just the last
 *  message, but never walks below `capturedThrough`, the position a prior callback
 *  of the SAME query already captured (or deliberately held at, for an
 *  all-empty run). Without that lower bound a second mid-query steer re-planned
 *  the whole run from scratch and the first steer was queued — and delivered to
 *  Claude — twice. */
export function planDeferredUserReplay(messages: Context["messages"], capturedThrough = 0): DeferredUserReplayPlan {
	const runStart = trailingUserRunStart(messages, capturedThrough);
	const trailingUsers = messages.slice(runStart);
	const prompt = trailingUsers.length > 0 ? extractUserPrompt(trailingUsers) : null;
	const blocks = trailingUsers.length > 0 ? extractUserPromptBlocks(trailingUsers) : null;
	return {
		runStart,
		userMessageCount: trailingUsers.length,
		prompt: prompt?.trim() ? prompt : null,
		blocks,
	};
}

async function* wrapPromptStream(content: ContentBlockParam[] | string): AsyncIterable<SDKUserMessage> {
	yield {
		type: "user",
		message: { role: "user", content } as MessageParam,
		parent_tool_use_id: null,
	};
}

// --- Provider helpers: tool resolution ---

// --- Provider helpers: tool bridge ---

// --- Query state ---
// QueryContext + context stack live in query-state.js so tests can import
// them without activating the extension. `ctx()`, `pushContext()`, `popContext()`
// are imported at the top of this file.

export function resolveMcpTools(context: Context, excludeToolName?: string): {
	mcpTools: Tool[];
	customToolNameToSdk: Map<string, string>;
	customToolNameToPi: Map<string, string>;
} {
	const mcpTools: Tool[] = [];
	const customToolNameToSdk = new Map<string, string>();
	const customToolNameToPi = new Map<string, string>();

	// Pi 0.86 moved tool declarations out of `context.tools` and into the
	// transcript's `system` entries, where getCurrentTools replays every
	// addition and removal in order. Reading the retired field left mcpTools
	// empty on every turn, so buildMcpServers created no custom-tools server
	// while the built-in denylist still applied — a session with no tools at
	// all (kendex#2749).
	for (const tool of getCurrentTools(context.messages ?? [])) {
		if (tool.name === excludeToolName) continue;
		// Never re-offer a tool the child owns natively. The claude.ai connector
		// namespace belongs to the child's own MCP servers, so a Pi tool sitting
		// on it would be advertised a SECOND time under our prefix — two names
		// for one capability, and the model picking the wrong one gets a real
		// `Tool... not found` from the dispatcher. It would also
		// be uncallable in any case: a `tool_use` under that namespace is treated
		// as child-executed and never handed to Pi (isChildExecutedTool), so
		// filtering here is what makes the two halves agree end to end.
		if (isChildExecutedTool(tool.name)) {
			debug(`resolveMcpTools: not re-offering child-native tool ${tool.name}`);
			continue;
		}
		const sdkName = `${MCP_TOOL_PREFIX}${tool.name}`;
		mcpTools.push(tool);
		// Case-insensitive aliases mean two tools differing only by case would
		// silently overwrite each other's mapping — surface it if it ever happens.
		const lowerName = tool.name.toLowerCase();
		const collision = customToolNameToSdk.get(lowerName);
		if (collision !== undefined && collision !== sdkName) {
			debug(`WARNING: resolveMcpTools lowercase alias collision: ${tool.name} overwrites mapping previously held by ${collision}`);
		}
		customToolNameToSdk.set(tool.name, sdkName);
		customToolNameToSdk.set(lowerName, sdkName);
		customToolNameToPi.set(sdkName, tool.name);
		customToolNameToPi.set(sdkName.toLowerCase(), tool.name);
	}

	return { mcpTools, customToolNameToSdk, customToolNameToPi };
}

// The integrity entry is written at most once per process, so a host that sends
// every turn without tools does not grow its session by one entry per turn.
let reportedToolBridgeGap = false;

/**
 * Record that a user turn resolved no pi tools. A host may send no tools on
 * purpose, so this is an observation for diagnostics, not a user notice: the
 * child runs without Claude Code's file and shell tools either way.
 */
export function reportToolBridgeGap(messageCount: number): void {
	debug(`provider: no bridged custom-tools server for a ${messageCount}-message context`);
	if (reportedToolBridgeGap) return;
	reportedToolBridgeGap = true;
	appendIntegrityEntry("bridged_tools_absent", { messageCount });
}

// finalizeToolUseTurnFromMcpInvocation moved to assistant-stream.ts: it is now
// the grace-timer ACTION armed by scheduleToolUseTurnEnd rather than an
// immediate end. The CLI invokes MCP handlers before message_delta arrives on
// every tool-use turn, and message_delta is what carries the real output-token
// count — ending the pi stream at handler invocation is what froze pi's
// per-turn output figures at the message_start placeholders (1–7 tokens).

// Creates an MCP server that bridges pi tools to the SDK. Each tool handler
// blocks on a Promise until pi delivers the tool result via streamSimple.
// Handlers claim their tool_call id by matching the actual MCP call
// (tool name + arguments) against the recorded tool_use blocks, then results
// are matched by ID. Handlers close over the captured `queryCtx`, ensuring they
// operate on the correct query's state even across pushContext/popContext calls.
function buildMcpServers(tools: Tool[], queryCtx: QueryContext): Record<string, McpSdkServerConfigWithInstance> | undefined {
	if (!tools.length) return undefined;
	const mcpTools = tools.map((tool) => ({
		name: tool.name,
		description: tool.description,
		inputSchema: jsonSchemaToZodShape(tool.parameters),
		handler: async (args?: Record<string, unknown>) => {
			const mappedArgs = mapToolArgs(tool.name, args);
			const claim = queryCtx.claimToolCall(tool.name, mappedArgs);
			const toolCallId = claim.toolCallId;
			if (!toolCallId) {
				debug(`WARNING: mcp handler ${tool.name} has no toolCallId (available=${claim.available})`);
				diagDump("tool_handler_unmatched", {
					toolName: tool.name,
					argKeys: argKeys(mappedArgs),
					available: claim.available,
					turnToolCallIds: queryCtx.turnToolCallIds,
					turnToolCalls: safeToolCallSummary(queryCtx.turnToolCalls),
				});
				appendIntegrityEntry("tool_handler_unmatched", {
					toolName: tool.name,
					argKeys: argKeys(mappedArgs),
					available: claim.available,
					turnToolCallIds: queryCtx.turnToolCallIds,
				});
				return { content: [{ type: "text", text: `Claude bridge internal error: no matching tool_call id for ${tool.name}` }], isError: true } satisfies McpResult;
			}
			if (claim.argsMismatch) {
				// Claimed anyway (sole same-name candidate) — record the divergence so
				// a schema/validator drift stays visible without stranding the call.
				debug(`mcp handler: ${tool.name} [${toolCallId}] claimed sole same-name call despite args mismatch`);
				diagDump("tool_claim_args_mismatch", {
					toolName: tool.name,
					toolCallId,
					handlerArgKeys: argKeys(mappedArgs),
					recordedArgKeys: argKeys(queryCtx.turnToolCalls.find((call) => call.id === toolCallId)?.arguments),
				});
			} else if (claim.match !== "tool-args" || claim.ambiguous) {
				debug(`mcp handler: ${tool.name} [${toolCallId}] claimed by ${claim.match}${claim.ambiguous ? " (ambiguous)" : ""}`);
			}
			const earlyResult = toolCallId ? takeQueuedOrParkedResult(queryCtx, toolCallId) : undefined;
			if (earlyResult !== undefined) {
				queryCtx.markToolResultResolved(toolCallId);
				debug(`mcp handler: ${tool.name} [${toolCallId}] → resolved from queue/parked (${queryCtx.pendingResults.size} queued, ${queryCtx.reapedResults.size} parked remaining)`);
				return earlyResult;
			}
			debug(`mcp handler: ${tool.name} [${toolCallId}] → waiting`);
			// Don't end the pi turn here — message_delta (real output tokens) and
			// message_stop are normally milliseconds behind this invocation. Arm the
			// grace timer instead; it force-finalizes only if they never arrive.
			scheduleToolUseTurnEnd(
				queryCtx,
				() => finalizeToolUseTurnFromMcpInvocation(queryCtx, toolCallId, tool.name, mappedArgs),
				`mcp-invocation:${tool.name}`,
			);
			return new Promise<McpResult>((resolve) => {
				queryCtx.pendingToolCalls.set(toolCallId, {
					toolName: tool.name,
					args: mappedArgs,
					generation: queryCtx.callbackGeneration,
					resolve: (result) => {
						queryCtx.markToolResultResolved(toolCallId);
						resolve(result);
					},
				});
			});
		},
	}));
	const instance = new McpServer({ name: MCP_SERVER_NAME, version: "1.0.0" });
	for (const tool of mcpTools) {
		instance.registerTool(tool.name, { description: tool.description, inputSchema: tool.inputSchema }, tool.handler);
	}
	return { [MCP_SERVER_NAME]: { type: "sdk", name: MCP_SERVER_NAME, instance } };
}


// --- Provider: streaming function ---
//
// Push-based streaming with MCP tool bridge:
// 1. streamSimple starts a query() and kicks off consumeQuery() in background
// 2. consumeQuery() iterates the SDK generator, pushing events to currentPiStream
// 3. On tool_use: ends the current pi stream, nulls it out. The MCP handler
//    blocks the generator naturally — no events arrive until resolved.
// 4. Pi executes the tool and calls streamSimple again. We swap in the replacement
//    stream, resolve the MCP handler, and the generator unblocks into that stream.
//
// Note: resetTurnState clears turnSawStreamEvent while the generator may still
// have queued messages from the previous turn. This is safe because step 3 nulls
// currentPiStream, so any leftover messages hit the `!ctx().currentPiStream` guard
// in consumeQuery and are skipped before resetTurnState runs.


// Claim the primary-instance token for this module instance if unclaimed, and
// report whether this instance is the primary. First-loaded instance wins,
// UNCONDITIONALLY (before any credential check), so a later subagent load can
// never become primary and steal registration ownership.
function claimPrimaryInstance(): boolean {
	const g = globalThis as Record<symbol, any>;
	if (!g[PRIMARY_INSTANCE_KEY]) g[PRIMARY_INSTANCE_KEY] = streamClaudeAgentSdk;
	return g[PRIMARY_INSTANCE_KEY] === streamClaudeAgentSdk;
}

// Release both process-global tokens this instance owns when its last live
// registration shuts down (including /reload).
// NOTE: this does NOT unregister the provider — pi's provider registry is
// process-lifetime state that survives module reload; the next loaded instance
// simply upserts its own provider object over ours (registerNativeProvider is
// replace-by-id), and logout-hiding is the provider's own auth check.
function releaseProviderTokens(event: string): void {
	const g = globalThis as Record<symbol, any>;
	if (g[CLAUDE_BRIDGE_ACCOUNT_HOST_SYMBOL] === BRIDGE_ACCOUNT_HOST) {
		g[CLAUDE_BRIDGE_ACCOUNT_HOST_SYMBOL] = undefined;
	}
	// Billing identity is request-lane state. The shutdown handler removes its
	// one lane after this call. The process publisher remains available to
	// sibling sessions and reads the shared lane registry across reloads until a
	// new primary replaces it.
	if (g[ACTIVE_STREAM_SIMPLE_KEY] === streamClaudeAgentSdk) {
		debug(`${event}: clearing ACTIVE_STREAM_SIMPLE_KEY`);
		g[ACTIVE_STREAM_SIMPLE_KEY] = undefined;
	}
	if (g[PRIMARY_INSTANCE_KEY] === streamClaudeAgentSdk) {
		debug(`${event}: clearing PRIMARY_INSTANCE_KEY`);
		g[PRIMARY_INSTANCE_KEY] = undefined;
	}
}

// Native (pi >=0.81) provider registration. Run at extension load, on every
// session_start, and at pre-spawn.
//
// 2.x registers UNCONDITIONALLY (once primary): credential-driven availability
// is the provider's own auth.check/resolve reporting configured-ness, so pi
// hides/shows claude-bridge models itself — the 1.x register/unregister state
// machine (decideRegistration) is gone. What each trigger does now:
//   - load: build + register the provider (queued by the loader until bindCore).
//   - session_start: re-upsert the SAME provider object. registerNativeProvider
//     is upsert-by-id and kicks pi's model-snapshot/availability refresh, so a
//     `claude login`/logout since the last session boundary is reflected
//     deterministically — the same guarantee the 1.x re-check gave — without
//     depending on pi's own refresh cadence.
//   - pre-spawn: same re-upsert, from the fail-fast path, so a mid-session
//     logout also flips availability at first use.
// Non-primary instances (subagents) never touch registration: pi's native
// registry REPLACES by id, so an unguarded subagent re-register would swap in
// its own streamSimple — the exact split-brain the tokens exist to prevent.
// On a pre-0.81 host the extension declines loudly (once) instead of
// registering wrongly through the legacy overload.
interface ProviderRegistration {
	provider?: Provider;
	session?: {
		id: string;
		cwd: string;
		modelId: string;
		projectTrusted: boolean;
		modelRegistry?: WeakRef<ExtensionContext["modelRegistry"]>;
		lifetime: AbortController;
		owner: ReturnType<typeof retainSessionOwner>;
		unregisterCleanup?: () => void;
	};
}

let liveRegistrations = 0;
let notifiedNativeUnsupported = false;

function applyProviderRegistration(pi: ExtensionAPI, registration: ProviderRegistration, trigger: string): void {
	const g = globalThis as Record<symbol, any>;
	const isPrimary = claimPrimaryInstance();
	if (!isPrimary) {
		debug(`${trigger}: registration noop — non-primary instance (module=${moduleInstanceId})`);
		return;
	}
	if (!supportsNativeProvider(_piAi)) {
		debug(`${trigger}: host pi-ai lacks createProvider; refusing to register (module=${moduleInstanceId})`);
		if (!notifiedNativeUnsupported) {
			notifiedNativeUnsupported = true;
			safeNotify(NATIVE_PROVIDER_UNSUPPORTED_MESSAGE, "error");
		}
		return;
	}
	const credentialed = hasClaudeCredentials() || Boolean(resolveClaudeAccountRouter());
	debug(`${trigger}: native registration upsert, credentialed=${credentialed} (module=${moduleInstanceId})`);
	// Account-default children read a synchronous snapshot, so prime the
	// default account without delaying registration. Managed profiles prime
	// per account. Required Calendar joins or starts a live read at child launch.
	// Pi's ModelRuntime disables catalog networking whenever PI_OFFLINE is set.
	if (process.env.PI_OFFLINE === undefined && hasClaudeCredentials() && connectorsEnabledFor(loadConfig(process.cwd()))) {
		primeConnectorServers();
	}
	// Claim ordering: stream guard BEFORE registerProvider so a concurrent
	// subagent can never observe a registered provider without an owner.
	g[ACTIVE_STREAM_SIMPLE_KEY] = streamClaudeAgentSdk;
	try {
		const owner = new WeakRef(pi);
		const refreshAvailability = () => {
			const api = owner.deref();
			if (api) applyProviderRegistration(api, registration, "pre-spawn");
		};
		const readModels = () => registration.provider?.getModels() ?? MODELS;
		registration.provider ??= buildNativeProvider(
			_piAi,
			MODELS,
			((model: Model<any>, context: Context, options?: SimpleStreamOptions) =>
				runWithSessionOwner(getRequestOwner(options?.headers), () =>
					streamClaudeAgentSdk(model, context, options, refreshAvailability, readModels))) as (...args: unknown[]) => unknown,
			process.env,
			// Availability includes a companion account pool: the router owns
			// credentials the direct existence probes cannot see.
			() => hasClaudeCredentials() || Boolean(resolveClaudeAccountRouter()),
			async (callerSignal) => {
				const session = registration.session;
				if (!session) throw new Error("Claude model refresh needs an active Pi session");
				const signal = AbortSignal.any([callerSignal, session.lifetime.signal]);
				signal.throwIfAborted();
				const { cwd, modelId, projectTrusted } = session;
				const registry = session.modelRegistry?.deref();
				const live = registry?.getProvider("anthropic")?.getModels() ?? [];
				const router = resolveClaudeAccountRouter();
				// Rank the pool without pinning a turn when the session has no route yet.
				const profile = router && (router.current(modelId, session.id) ?? router.acquire({ modelId }));
				const supported = await probeClaudeModels({ cwd, projectTrusted, profile, signal });
				signal.throwIfAborted();
				return { live, supported };
			},
		);
		pi.registerProvider(registration.provider);
	} catch (err) {
		// Self-heal: release ONLY the stream guard we just claimed so a later
		// re-check retries cleanly. Keep PRIMARY_INSTANCE_KEY: releasing it would
		// reopen the subagent ownership-steal window.
		if (g[ACTIVE_STREAM_SIMPLE_KEY] === streamClaudeAgentSdk) g[ACTIVE_STREAM_SIMPLE_KEY] = undefined;
		debug(`${trigger}: registerProvider threw; released stream guard for retry (kept primary):`, err);
	}
}

/** Notice closing the live prompt of a query that replaces one whose Pi history
 *  was replaced, after the request that query was still answering. Pi's
 *  context before its trailing user run becomes imported history — the
 *  summary, the retained messages and the results of the tool calls that
 *  already ran. */
export const HISTORY_REPLACED_PROMPT = "Pi rewrote the conversation history before this message (compaction or history navigation). That history is complete, including the results of every tool call that has already run. The request above was still being answered when it was rewritten: continue it from where the history ends, and do not repeat a tool call whose result is already in the history.";
const stopDeferredConnectorWait = new WeakMap<QueryContext, () => void>();

/** Whether `a` and `b` are one user message Pi handed over twice. Pi deep-copies
 *  its context for every provider call (its extension context transform), so
 *  the same message never arrives as the same object, only as a copy with the
 *  same timestamp and content. The timestamp keeps apart two messages the user
 *  sent with the same text. */
function isSameUserMessage(a: Context["messages"][number], b: Context["messages"][number]): boolean {
	return a.role === "user" && b.role === "user" && a.timestamp === b.timestamp && JSON.stringify(a.content) === JSON.stringify(b.content);
}

/** The call that replaces a query whose Pi history was replaced. Every message
 *  Pi holds before its trailing user run is imported as history, trailing tool
 *  results included, so each stays paired with its tool call and present
 *  exactly once.
 *
 *  `pending` is the request the dying query was answering and the steers it
 *  captured. Pi's context may no longer hold them (a summary can replace
 *  them), so they are live input again: they lead the prompt, then the user
 *  run the callback itself ends in, minus any message of `pending` that run
 *  already holds, then the notice. The options tell the replacement which
 *  messages Pi does not hold. */
function historyRestartCall(restart: QueryRestartRequest, pending: Context["messages"]): { context: Context; options: BridgeStreamOptions } {
	const piMessages = restart.context.messages;
	const runStart = trailingUserRunStart(piMessages);
	const trailingRun = piMessages.slice(runStart);
	const heldByPi = (message: Context["messages"][number]) => trailingRun.some((held) => isSameUserMessage(held, message));
	const request = [...pending.filter((message) => !heldByPi(message)), ...trailingRun];
	return {
		context: {
			...restart.context,
			messages: [...piMessages.slice(0, runStart), ...request, { role: "user", content: HISTORY_REPLACED_PROMPT, timestamp: Date.now() }],
		},
		options: { ...restart.options, [HISTORY_RESTART_KEY]: { request, piMessageCount: piMessages.length } },
	};
}

/** Pi replaced the conversation's history: pi /compact and session-tree
 *  navigation (rewind / fork-at-point / branch switch) both mutate pi's messages
 *  array out from under the bridge. syncSharedSession's REUSE check would
 *  otherwise see slice(cursor) === [] (or skip entries) and keep --resume'ing a
 *  CC session that does not match pi's history; /compact in particular triggers
 *  CC's autocompact-thrashing guard. Force the next call down the REBUILD path,
 *  and mark an ACTIVE query stale so the next provider callback restarts it
 *  rather than continuing it on history Pi has thrown away.
 *
 *  Exported for the compaction-restart unit test; pi.on wires the two events. */
export function onPiHistoryReplaced(event: string): void {
	const activeSession = getSharedSession();
	const queryCtx = ctx();
	// Whether THIS call requests a restart. A query with no claim on the shared
	// record — a reentrant subagent, a foreign one-shot — is running its own
	// conversation, so pi's replacement is not its history and it is never
	// restarted on it. Read here rather than off piHistoryReplaced below, which
	// outlives a query that ended without its restart.
	const running = queryCtx.activeQuery !== null;
	const restarts = running && !queryCtx.detachedFromSharedSession;
	if (running) {
		if (restarts) queryCtx.piHistoryReplaced = true;
		// A restart re-imports the interrupted calls' results from pi's own
		// history, so their interruption is expected teardown rather than the
		// integrity fault an unhandled one reports.
		reportToolResultMismatch(queryCtx, event, activeSession?.cwd ?? process.cwd(), { expectedInterruption: restarts });
	}
	if (activeSession) {
		debug(`${event}: marking needsRebuild on session ${activeSession.sessionId.slice(0, 8)}`);
		// A restart kills the child, which goes on flushing its jsonl: rebuilding
		// in place would race that writer, so the replacement takes a new session
		// id and leaves the old transcript alone. A compaction that kills nothing
		// has no writer to race and rebuilds in place.
		markSessionForRebuild({ forceRotate: restarts });
	}
}

/** Provider entry point. Pi calls this for each prompt and each tool result.
 *  Two cases: tool result delivery (active query) or fresh query. Exported for
 *  the rotation-stream unit tests, which drive it with a fake SDK factory. */
export function streamClaudeAgentSdk(
	model: Model<any>, context: Context, options?: ClaudeBridgeStreamOptions, refreshAvailability?: () => void,
	readModels?: () => readonly BridgeModelMetadata[],
): AssistantMessageEventStream {
	// /bug can carry the live Pi id, so a one-shot cannot own that lane.
	const piOneShot = options?.cacheRetention === "none";
	const laneId = piOneShot ? `one-shot:${randomUUID()}` : options?.sessionId;
	const releaseEphemeralLane = (): void => {
		if (!piOneShot || laneId === undefined) return;
		deleteSharedSessionLane(laneId);
		deleteQueryLane(laneId);
		deleteBillingIdentityLane(laneId);
	};
	return runInRequestLane(laneId, () => {
		try {
			return streamClaudeAgentSdkInLane(model, context, options, piOneShot, releaseEphemeralLane, refreshAvailability, readModels);
		} catch (error) {
			releaseEphemeralLane();
			throw error;
		}
	});
}

function streamClaudeAgentSdkInLane(
	model: Model<any>, context: Context, options: ClaudeBridgeStreamOptions | undefined,
	piOneShot: boolean, releaseEphemeralLane: () => void, refreshAvailability?: () => void,
	readModels?: () => readonly BridgeModelMetadata[],
): AssistantMessageEventStream {
	const stream = newAssistantMessageEventStream();
	const laneId = currentRequestLaneId();

	// DEBUG: trace followUp message triggering
	const lastMsgRole = context.messages[context.messages.length - 1]?.role;
	const cwd = (options as { cwd?: string } | undefined)?.cwd ?? process.cwd();
	debug(`provider: streamClaudeAgentSdk called, activeQuery=${!!ctx().activeQuery}, lastMsgRole=${lastMsgRole}, isReentrant=${ctx().activeQuery !== null}`);

	// --- Tool result delivery ---
	// Pi appends tool results to context and calls back. Extract this turn's results
	// (everything after the last assistant message) and match against waiting MCP
	// handlers. Results that arrive before their handler get queued in pendingResults.
	if (ctx().activeQuery) {
		const queryCtx = ctx();
		const activeTurn = activeTurns.get(queryCtx);
		// Usage-limit and idle errors can end the stream from inside SDK consumption.
		if (queryCtx.handledTerminalError && activeTurn) {
			queryCtx.abortedQueryTeardown ??= activeTurn.teardownDone;
		}
		const abortedTeardown = queryCtx.abortedQueryTeardown;
		if (abortedTeardown) {
			// Pi can submit its next request as soon as a terminal result lands.
			// It cannot continue a child whose teardown still owns this lane.
			debug("provider: next request will wait for query teardown");
			void abortedTeardown
				.then(async () => {
					for await (const event of streamClaudeAgentSdk(model, context, options, refreshAvailability, readModels)) stream.push(event);
					stream.end();
				})
				.catch((error) => {
					debug("provider: call after query teardown failed:", error);
					stream.push({ type: "error", reason: "error", error: failedTurnOutput(model, "error", error instanceof Error ? error.message : String(error)) });
					stream.end();
				});
			return stream;
		}
		const allResults = extractAllToolResults(context);
		// pi-web-access answer mode awaits a standalone completion before Pi can
		// deliver its tool result. Treating that prompt as a continuation steals
		// the parent's stream and waits on the very tool awaiting this stream.
		// A real continuation carries the forwarded call in its conversation,
		// including steer-only callbacks and split result batches.
		const carriesForwardedCall = context.messages.some((message) => message.role === "assistant"
			&& message.content.some((block) => block.type === "toolCall" && queryCtx.forwardedToolCallIds.has(block.id)));
		if (!queryCtx.piHistoryReplaced && queryCtx.awaitingPiToolResults && allResults.length === 0 && !carriesForwardedCall) {
			const error = failedTurnOutput(model, "error", "Claude bridge is waiting for a tool in this conversation. A nested model request cannot run in the same conversation until that tool returns. Retry after the tool finishes, or use another provider or a separate sessionId for the nested request.");
			queueMicrotask(() => {
				stream.push({ type: "error", reason: "error", error });
				stream.end();
			});
			return stream;
		}
		// User input has its own persistence requirement. A tool-result callback
		// with no explicit option continues the query that already ran the tool.
		if (activeTurn) {
			const hasUserInput = lastMsgRole === "user";
			const checksPersistence = hasUserInput || options?.persistSession !== undefined;
			const persistenceMismatch = checksPersistence && (options?.persistSession === false) !== activeTurn.nonPersistent;
			if (persistenceMismatch || (hasUserInput && activeTurn.nonPersistent)) {
				// A single Pi callback can carry both a steer and a completed
				// tool result. Interruption releases SDK handlers waiting on it.
				activeTurn.abort();
				const refusal = persistenceMismatch
					? "Claude bridge is running a query with different session persistence. Submit a new request or use a separate sessionId."
					: NON_PERSISTENT_STEER_ERROR;
				const error = failedTurnOutput(model, "error", refusal);
				queueMicrotask(() => {
					stream.push({ type: "error", reason: "error", error });
					stream.end();
				});
				return stream;
			}
		}
		if (queryCtx.piHistoryReplaced) {
			// Pi compacted or navigated this conversation while the query ran, so the
			// query's Claude session holds history Pi has replaced. Restart from THIS
			// context instead of delivering into it: Pi's messages already carry every
			// tool call Pi executed, so the rebuilt session imports each result once
			// and no such tool runs again. The dying query's own chain performs the
			// restart, once teardown has released the query state.
			//
			// Except when the CHILD ran a call pi never sees — a claude.ai connector,
			// or a foreign MCP tool it loaded from filesystem settings. Those calls are
			// never mirrored into pi's messages and their results are observed at most,
			// never recorded, so no rebuild from pi's context can carry them. Handing
			// the replacement a history missing an account-visible call, under a
			// prompt saying every result is present, invites the model to run it
			// again. Keep this query on its stale history instead, and keep the
			// marker set: pi replaced the history whether or not the bridge acts on
			// it, so the record this query writes as it ends must still say so or the
			// NEXT turn resumes the history the compaction threw away. Report the
			// refusal once, not once per remaining tool result.
			if (queryCtx.childSideCalls.size > 0) {
				if (!queryCtx.reportedHistoryRestartDecline) {
					queryCtx.reportedHistoryRestartDecline = true;
					const names = [...new Set([...queryCtx.childSideCalls.values()].map((call) => call.name))];
					debug(() => `provider: pi replaced this query's history, but ${queryCtx.childSideCalls.size} child-executed call(s) are absent from pi's context; not restarting (${names.join(", ")})`);
					appendIntegrityEntry("history_restart_declined", { reason: "child-executed calls pi's history cannot carry", count: queryCtx.childSideCalls.size, names });
				}
			} else {
				// Consumed: the pending request carries the replacement from here, and
				// persistSession reads it there.
				queryCtx.piHistoryReplaced = false;
				queryCtx.restartRequest = { model, context, options, stream };
				// Nothing the dying query still emits belongs to the new history.
				queryCtx.currentPiStream = null;
				debug(`provider: pi replaced this query's history; restarting from ${context.messages.length} message(s)`);
				stopDeferredConnectorWait.get(queryCtx)?.();
				abortSdkQuery(queryCtx.activeQuery);
				return stream;
			}
		}
		queryCtx.currentPiStream = stream;
		queryCtx.resetTurnState(model);
		// A fresh callback separates handlers registered for settled turns from
		// ones racing this callback's own stream — the stranded drain below only
		// ever touches the former.
		queryCtx.callbackGeneration += 1;
		activeStreamIdleWatchdogs.get(queryCtx)?.refresh();
		debug(`provider: tool results, ${allResults.length} results, ${queryCtx.pendingToolCalls.size} waiting handlers, ctx.msgs=${context.messages.length}`);
		const unmatchedResultIds: string[] = [];
		for (const result of allResults) {
			const id = result.toolCallId;
			if (id && !queryCtx.hasRecordedToolCall(id) && !queryCtx.forwardedToolCallIds.has(id)) {
				// A forwarded id is always legitimate even after the per-message
				// records reset — Pi only answers calls it was handed (steer-split
				// results land here after a boundary wiped the turn records).
				queryCtx.markToolResultUnmatched(id);
				unmatchedResultIds.push(id);
				debug(`ERROR: tool result [${id}] has no registered tool_call id; refusing to queue or deliver`);
				continue;
			}
			queryCtx.markToolResultDelivered(id);
			if (id && queryCtx.pendingToolCalls.has(id)) {
				const pending = queryCtx.pendingToolCalls.get(id)!;
				queryCtx.pendingToolCalls.delete(id);
				debug(`provider: resolving ${pending.toolName} [${id}]${result.isError ? " (error)" : ""}`, describeBlocks(result.content));
				pending.resolve(result);
			} else if (id) {
				queryCtx.pendingResults.set(id, result);
				debug(`provider: queued result [${id}] (${queryCtx.pendingResults.size} pending)`);
			} else {
				debug(`WARNING: tool result without toolCallId, cannot match`);
			}
			if (queryCtx.pendingToolCalls.size > 0 && queryCtx.pendingResults.size > 0) {
				// Legitimate under staggered SDK invocation (a waiting steer-split
				// handler while a sibling's result queues) — informational only.
				debug(`note: handlers and queued results coexist: handlers=${queryCtx.pendingToolCalls.size} results=${queryCtx.pendingResults.size}`);
			}
		}
		if (unmatchedResultIds.length > 0) {
			const errorResult: McpResult = {
				content: [{ type: "text", text: `Claude bridge internal error: ${unmatchedResultIds.length} tool result(s) did not match any registered tool_call id. The turn was stopped to avoid delivering tool output to the wrong call. Unmatched ids: ${unmatchedResultIds.slice(0, 8).join(", ")}${unmatchedResultIds.length > 8 ? ", ..." : ""}` }],
				isError: true,
			};
			for (const [pendingId, pending] of queryCtx.pendingToolCalls) {
				// The model is told these calls were stopped; an unforwarded one must
				// never be dispatched by a later replay behind that message’s back.
				if (!queryCtx.forwardedToolCallIds.has(pendingId)) queryCtx.deadToolCallIds.add(pendingId);
				pending.resolve(errorResult);
			}
			queryCtx.pendingToolCalls.clear();
			reportToolResultMismatch(queryCtx, "unmatched tool result", cwd);
		}
		if (queryCtx.pendingToolCalls.size > 0) {
			// A waiting handler whose call never reached Pi can never be answered —
			// fail it now with a retryable error instead of letting the SDK await it
			// indefinitely.
			// Forwarded-but-unanswered handlers stay: steer-split batches legitimately
			// deliver their results in a later callback.
			const stranded = drainStrandedToolCalls(queryCtx);
			if (stranded.length > 0) {
				const names = stranded.map((entry) => entry.toolName).join(", ");
				debug(`provider: failed ${stranded.length} stranded MCP handler(s) never forwarded to Pi: ${names}`);
				diagDump("tool_handlers_stranded", { count: stranded.length, stranded });
				appendIntegrityEntry("tool_handlers_stranded", { count: stranded.length, stranded });
				safeNotify(`Claude bridge: failed ${stranded.length} tool call(s) that never reached Pi before their turn ended (${names}). The model saw a retryable error.`, "warning");
			}
			if (queryCtx.pendingToolCalls.size > 0) {
				debug(`WARNING: ${queryCtx.pendingToolCalls.size} MCP handlers still waiting after delivering ${allResults.length} results`);
				safeNotify(`Claude bridge: ${queryCtx.pendingToolCalls.size} tool handler(s) still waiting — provider may be stuck`, "warning");
			}
		}

		// Detect user messages (steer/followUp) that pi injected into context
		// during the active query. This happens when:
		//   - User sends a steer while a tool is executing; pi drains the steer
		//     queue at the turn boundary and appends it to context alongside the
		//     tool result, then calls the provider again.
		//   - A followUp is delivered between tool-result turns.
		// The bridge can't forward these mid-query (the SDK query is in progress),
		// so we save them for replay as continuation queries after consumeQuery ends.
		// The cursor may only advance over messages actually captured for replay:
		// claiming Claude owns a user message that was never deferred is permanent
		// silent input loss ( — only the LAST of several trailing user
		// messages was captured while the cursor skipped them all).
		let capturedThrough = context.messages.length;
		if (lastMsgRole === "user") {
			// Bound the plan at this query's own captured position (latestCursor
			// Math.max-advances with every callback's capturedThrough below), so a
			// second steer callback only queues messages BEYOND what the first one
			// already owns — re-planning the whole trailing run queued the earlier
			// steer twice. latestCursor, not the shared record's
			// cursor, deliberately: it lives on this QueryContext, so it is correct
			// for reentrant and detached foreign queries too, whose contexts the
			// shared cursor does not index.
			const replay = planDeferredUserReplay(context.messages, queryCtx.latestCursor);
			// Image-only runs have no usable text but must still replay — capture
			// whenever EITHER form has content.
			if (replay.prompt || replay.blocks) {
				ctx().deferredUserMessages.push({ text: replay.prompt ?? "", blocks: replay.blocks ?? undefined, messages: context.messages.slice(replay.runStart) });
				debug(`provider: deferred ${replay.userMessageCount} user message(s) for replay after query: ${describePrompt(replay.prompt, replay.blocks)}`);
			} else {
				capturedThrough = replay.runStart;
				diagDump("deferred_user_replay_skipped", {
					contextLength: context.messages.length,
					runStart: replay.runStart,
					userMessageCount: replay.userMessageCount,
					messageRoles: context.messages.map((m, i) => `[${i}]${m.role}`).join(" "),
				});
			}
		}

		// Cursor may only ADVANCE, and only for a query that holds the record's
		// claim. A reentrant subagent call routed through this instance arrives
		// here with a SHORT foreign context (its own [user…] conversation, not
		// the one the cursor indexes). Writing its length would shrink the
		// parent cursor and make the next REUSE replay already-owned history.
		// The stackDepth guard covers a pushed subagent context; the detached
		// flag covers a foreign one-shot on the top-level ctx, whose GROWN
		// mid-query context could otherwise out-length the parent's cursor and
		// advance it past history Claude never saw; Math.max
		// remains the backstop for a legacy-record foreign context the
		// fingerprint guard could not classify.
		const activeSession = getSharedSession();
		if (activeSession && stackDepth() === 0 && !queryCtx.detachedFromSharedSession) {
			setSharedSession({ ...activeSession, cursor: Math.max(activeSession.cursor, capturedThrough) });
		}
		queryCtx.latestCursor = Math.max(queryCtx.latestCursor, capturedThrough);
		return stream;
	}

	// --- Orphaned tool result (e.g. user aborted a tool call) ---
	// The query is gone but pi still delivered the result. Nothing to do — just
	// emit end_turn so pi waits for the next real user message.
	const lastMsg = context.messages[context.messages.length - 1];
	if (lastMsg?.role === "toolResult") {
		debug(`provider: orphaned tool result after abort, emitting end_turn`);
		// The detached flag deliberately survives query end: an orphaned result
		// from a foreign one-shot indexes ITS conversation, and writing that
		// length here would move (even shrink) the parent's cursor.
		const activeSession = getSharedSession();
		if (activeSession && stackDepth() === 0 && !ctx().detachedFromSharedSession) setSharedSession({ ...activeSession, cursor: context.messages.length });
		const c = ctx();  // capture current context for the microtask
		queueMicrotask(() => {
			c.resetTurnState(model);
			stream.push({ type: "done", reason: "stop", message: c.turnOutput });
			stream.end();
			releaseEphemeralLane();
		});
		return stream;
	}

	// --- Fresh query ---
	const scopeForChild = () => piOneShot ? { scope: "none" } as const : sessionConnectorScope(laneId);
	const failBeforeQuery = (failure: string | RequiredConnectorUnavailable, reason: "error" | "aborted" = "error"): AssistantMessageEventStream => {
		const output = failedTurnOutput(model, reason, typeof failure === "string" ? failure : failure.message);
		if (typeof failure !== "string") Object.assign(output, failure.streamDetails);
		queueMicrotask(() => {
			stream.push({ type: "error", reason, error: output });
			stream.end();
			releaseEphemeralLane();
		});
		return stream;
	};
	const recordBillingIdentity = beginBillingIdentityAttempt();

	// Fail-fast credential re-check (only for a fresh query — NEVER for
	// tool-result delivery of an in-flight query, handled above, where creds were
	// valid at start and failing mid-turn would break tool pairing). This bounds
	// the logout-visibility window from "next session boundary" to "first use":
	// if neither a direct Claude login nor a companion account pool exists,
	// (a) re-upsert the provider (primary-only) so pi's availability recompute
	// hides the models, and (b) fail this request with a clear, actionable
	// message instead of letting the SDK spawn die with a generic error. The
	// check is cheap (existsSync + env reads only, no credential contents).
	if (!hasClaudeCredentials() && !resolveClaudeAccountRouter()) {
		try { refreshAvailability?.(); } catch { /* best effort */ }
		const message = "Claude account not connected — connect an account (or run `claude login`) and retry.";
		debug(`provider: pre-spawn credential check failed; failing fast: ${message}`);
		return failBeforeQuery(scopeForChild().scope === "required-google-calendar"
			? new RequiredConnectorUnavailable("authentication")
			: message);
	}

	const router = resolveClaudeAccountRouter();
	const rotationOptions = options as BridgeStreamOptions | undefined;
	const rotationState: RotationRequestState = rotationOptions?.[ROTATION_STATE_KEY] ?? {
		excludedProfileIds: new Set<string>(),
		attempts: 0,
	};
	let account: ClaudeAccountRoute | undefined;
	if (router) {
		try {
			account = router.acquire({
				modelId: model.id,
				sessionId: options?.sessionId,
				excludedProfileIds: [...rotationState.excludedProfileIds],
				forceRerank: rotationState.attempts > 0,
				reason: rotationState.attempts > 0 ? "automatic-failover" : undefined,
			});
			rotationState.attempts += 1;
		} catch (error) {
			const message = error instanceof Error ? error.message : String(error);
			const resetAtMs = Number((error as { resetAtMs?: unknown })?.resetAtMs);
			const rateLimitType = (error as { rateLimitType?: unknown })?.rateLimitType;
			const errorOutput = failedTurnOutput(model, "error", message);
			if (Number.isFinite(resetAtMs)) {
				Object.assign(errorOutput, { resetAtMs, rateLimitType });
				emitRateLimitEvent({
					model: model.id,
					provider: model.provider,
					rateLimitType: rateLimitType ?? "all_accounts",
					reason: message,
					resetAt: new Date(resetAtMs).toISOString(),
					resetAtMs,
					source: "claude-bridge",
					status: "rejected",
				});
			}
			queueMicrotask(() => {
				stream.push({ type: "error", reason: "error", error: errorOutput });
				stream.end();
				releaseEphemeralLane();
			});
			return stream;
		}
	}

	const accountScope = accountSessionScope(account);
	// Deferred children use the credentials and storage selected here even if
	// the host changes profiles while an inventory read is pending.
	const childEnv = account ? subscriberProfileEnv(account) : { ...process.env };
	const claudeDir = getClaudeDir(accountScope.claudeConfigDir ?? childEnv.CLAUDE_CONFIG_DIR);
	const inventorySource = captureConnectorInventorySource(undefined, childEnv);
	const prepareConnectors = (config?: Config) => prepareConnectorInventory(
		scopeForChild, () => {
			const current = loadConfig(cwd);
			config ??= current;
			return connectorsEnabledFor(current);
		}, inventorySource,
		(credentialDir, signal) => refreshConnectorCredentials({
			cwd, childEnv: { ...childEnv, ...inventorySource.env }, credentialDir, signal,
			configuredExecutable: config?.provider?.pathToClaudeCodeExecutable,
		}),
	);
	const resolveConnectors = (inventory: ConnectorInventoryRead | undefined, enabled: boolean) =>
		resolveConnectorQueryScope(scopeForChild(), enabled, inventorySource, inventory);
	const launch = (bridgeConfig: Config, inventory?: ConnectorInventoryRead) => {
		let connectorScope: ConnectorQueryScope;
		try {
			connectorScope = resolveConnectors(inventory, connectorsEnabledFor(bridgeConfig));
		} catch (error) {
			if (!(error instanceof RequiredConnectorUnavailable)) throw error;
			return failBeforeQuery(error);
		}
		// Capture the catalog at child launch. Tool results use the running
		// query's snapshot, which also carries into restart and retry callbacks.
		return withBridgeModels(readModels?.() ?? currentBridgeModels(), () => startClaudeQuery({
			model, context, options, stream, cwd, lastMsgRole, piOneShot, releaseEphemeralLane, refreshAvailability, recordBillingIdentity,
			account, router, rotationState, bridgeConfig, accountScope, childEnv, claudeDir, connectorScope, prepareConnectors,
			resolveReplayConnectors: (inventory, allowedAtStart) => {
				const enabledNow = connectorsEnabledFor(loadConfig(cwd));
				if (!allowedAtStart && enabledNow && scopeForChild().scope === "required-google-calendar") {
					const refusal = new RequiredConnectorUnavailable("disabled");
					refusal.message = "Account connectors were off when this turn started. Submit a fresh turn.";
					throw refusal;
				}
				return resolveConnectors(inventory, allowedAtStart && enabledNow);
			},
		}));
	};
	const signal = options?.signal;
	if (signal?.aborted && scopeForChild().scope === "required-google-calendar") return failBeforeQuery("Operation aborted", "aborted");
	const bridgeConfig = loadConfig(cwd);
	const pending = prepareConnectors(bridgeConfig);
	if (!pending) return launch(bridgeConfig);

	// Only required Calendar can wait here. Do not claim a query context or
	// touch the transcript until the lookup succeeds and the request is live.
	const onAbort = () => {
		pending.release();
		failBeforeQuery("Operation aborted", "aborted");
	};
	signal?.addEventListener("abort", onAbort, { once: true });
	void pending.result.then((inventory) => {
		if (signal?.aborted) return;
		signal?.removeEventListener("abort", onAbort);
		launch(loadConfig(cwd), inventory);
	}).catch((error) => {
		if (!signal?.aborted) failBeforeQuery(String(error));
	}).finally(() => {
		pending.release();
		signal?.removeEventListener("abort", onAbort);
	});
	return stream;
}

function startClaudeQuery({
	model, context, options, stream, cwd, lastMsgRole, piOneShot, releaseEphemeralLane, refreshAvailability, recordBillingIdentity,
	account, router, rotationState, bridgeConfig, accountScope, childEnv, claudeDir, connectorScope, prepareConnectors, resolveReplayConnectors,
}: {
	model: Model<any>;
	context: Context;
	options?: ClaudeBridgeStreamOptions;
	stream: AssistantMessageEventStream;
	cwd: string;
	lastMsgRole: Context["messages"][number]["role"] | undefined;
	piOneShot: boolean;
	releaseEphemeralLane: () => void;
	refreshAvailability?: () => void;
	recordBillingIdentity: ReturnType<typeof beginBillingIdentityAttempt>;
	account?: ClaudeAccountRoute;
	router: ClaudeAccountRouterV1 | undefined;
	rotationState: RotationRequestState;
	bridgeConfig: Config;
	accountScope: ReturnType<typeof accountSessionScope>;
	childEnv: NodeJS.ProcessEnv;
	claudeDir: string;
	connectorScope: ConnectorQueryScope;
	prepareConnectors: () => ReturnType<typeof prepareConnectorInventory>;
	resolveReplayConnectors: (inventory: ConnectorInventoryRead | undefined, allowedAtStart: boolean) => ConnectorQueryScope;
}): AssistantMessageEventStream {
	// 1. Determine reentrancy and push parent context if needed.
	const isReentrant = ctx().activeQuery !== null;
	if (isReentrant) pushContext();
	debug(`provider: fresh query setup, isReentrant=${isReentrant}, stackDepth=${stackDepth()}`);

	// 2. Fresh child context — constructor already gave us clean Maps and empty
	//    arrays. For a reused top-level context, clear explicitly.
	ctx().currentPiStream = stream;
	ctx().pendingToolCalls.clear();
	ctx().pendingResults.clear();
	ctx().reapedResults.clear();
	// Teardown flushed the previous query's calls; carrying them into this one
	// would make it look like it ran child-side calls it never ran.
	ctx().childSideCalls.clear();
	ctx().clearRequiredConnectorCounts();
	ctx().forwardedToolCallIds.clear();
	ctx().clearPiToolResultObligations();
	ctx().deadToolCallIds.clear();
	ctx().callbackGeneration = 0;
	ctx().deferredUserMessages = [];
	ctx().abortedQueryTeardown = null;
	ctx().resetTurnState(model);
	ctx().resetToolTracking();
	ctx().latestCursor = 0;
	ctx().committedOutput = false;
	// This query is built from the context Pi holds now; only a replacement that
	// arrives while it runs makes it stale.
	ctx().piHistoryReplaced = false;
	ctx().reportedHistoryRestartDecline = false;
	const nonPersistent = options?.persistSession === false;
	// A detached query leaves the shared record alone, including during Pi
	// callbacks and teardown. Foreign conversations are classified during sync.
	ctx().detachedFromSharedSession = isReentrant || nonPersistent;

	const queryModel = account?.modelId && account.modelId !== model.id
		? { ...model, id: account.modelId, name: modelDisplayName(account.modelId) }
		: model;
	if (!currentBridgeModels().some((entry) => entry.id === queryModel.id) && takeUnknownModelNotice()) {
		debug(`model-resolution: unknown=${queryModel.id}`);
		safeNotify(`Pi Claude uses ${queryModel.id} as requested. Claude Code chooses its fallback.`, "warning");
	}
	if (queryModel.id !== model.id) {
		// Stamp the output model on EVERY attempt (each retry resets turn state),
		// but toast each distinct model at most once per request: with up to 16
		// rotation attempts, every retry re-enters this block and would otherwise
		// repeat an identical switch notice. A DIFFERENT model first selected
		// mid-rotation still announces itself.
		updateTurnOutputModel(queryModel.id);
		if (rotationState.announcedModelId !== queryModel.id) {
			rotationState.announcedModelId = queryModel.id;
			safeNotify(
				account?.fallbackReason === "fable-quota"
					? `Every ready account rejected Claude Fable; using ${modelDisplayName(queryModel.id)}.`
					: `Pi Claude switched to ${modelDisplayName(queryModel.id)}.`,
				"info",
			);
		}
	}
	const { mcpTools, customToolNameToSdk, customToolNameToPi } = resolveMcpTools(context);
	// Same 0.86 move as the tools above: the prompt now lives in the transcript's
	// `system` entries, so `context.systemPrompt` is undefined and the skills
	// block and pi prompt-context appends silently vanished from the child's
	// prompt. getCurrentSystemPrompt replays those entries into the current text.
	const resolvedSystemPrompt = getCurrentSystemPrompt(context.messages ?? []) || undefined;

	// Config + executable preflight run BEFORE syncSharedSession on purpose: the
	// sync's REBUILD path is destructive (deleteSession + createSession + save),
	// so a misconfigured executable must fail this query while the previous
	// session file is still intact.
	const providerSettings = bridgeConfig.provider ?? {};
	const claudeExecutable = resolveClaudeExecutable(providerSettings.pathToClaudeCodeExecutable);
	const claudeExecutablePreflight = claudeExecutable ? preflightClaudeExecutable(claudeExecutable, cwd) : undefined;

	const built = buildClaudeQueryOptions({
		cwd,
		queryModel,
		account,
		childEnv,
		bridgeConfig,
		systemPrompt: resolvedSystemPrompt,
		reasoning: options?.reasoning,
		persistSession: options?.persistSession,
		connectorScope,
		mcpServers: buildMcpServers(mcpTools, ctx()),
		claudeExecutable,
	});

	// Buffer protocol setup events until the first visible output so a failed
	// pre-output attempt can retry without leaking duplicate setup frames.
	// Capture the context because commit can fire with a subagent pushed above it.
	const attemptCtx = ctx();
	const attemptBuffer = account
		? new RetryEventBuffer(stream, () => attemptCtx.markOutputCommitted())
		: undefined;
	if (attemptBuffer) attemptCtx.currentPiStream = attemptBuffer as unknown as AssistantMessageEventStream;

	const cursorBeforeSync = getSharedSession()?.cursor ?? null;
	// A REENTRANT (subagent) query never touches the module-level shared
	// session: syncSharedSession's REBUILD path is destructive to the PARENT's
	// session file, and any resume id borrowed from the parent would splice the
	// subagent's turn into the parent's conversation of record. It runs as a
	// clean one-shot instead (Case-1 semantics — no resume, prompt is the
	// trailing message; the child session id lives in the QueryContext only).
	// Skipping SDK persistence alone would still let bridge sync import Pi's
	// history to disk. Start a detached query over the pending user messages.
	const syncResult = nonPersistent
		? { sessionId: null, promptStart: trailingUserRunStart(context.messages) }
		: isReentrant
			? { sessionId: null, promptStart: context.messages.length - 1 }
			: syncSharedSession(context.messages, cwd, customToolNameToSdk, queryModel.id, accountScope, claudeDir);
	const { sessionId: resumeSessionId, promptStart } = syncResult;
	// A FOREIGN-conversation query (conversation-fingerprint mismatch against
	// the shared record — a subagent-shaped request arriving while the parent
	// is IDLE,) also runs as a clean one-shot and gets the same
	// hands-off treatment as a reentrant one below: never persist over the
	// module-level record, never mark it for rebuild. The flag also rides the
	// QueryContext so the mismatch/abort/teardown paths that mutate the record
	// OUTSIDE this closure (reportToolResultMismatch, the cursor advances in
	// the delivery paths above) observe the same non-claim.
	const foreignContext = syncResult.foreignContext === true;
	if (foreignContext) ctx().detachedFromSharedSession = true;
	// Identity anchor stamped onto every record this outermost query persists,
	// so the record created by a Case-1 clean start is protected from the very
	// next idle-window foreign query.
	const conversationFp = ctx().detachedFromSharedSession ? undefined : conversationFingerprint(context.messages);
	const promptMessages = context.messages.slice(promptStart);
	const promptBlocks = extractUserPromptBlocks(promptMessages);
	let promptText = extractUserPrompt(promptMessages) ?? "";
	const historyRestart = (options as BridgeStreamOptions | undefined)?.[HISTORY_RESTART_KEY];
	// The cursor bound: a replacement query's appended request and notice are
	// not Pi's messages.
	const piMessageCount = historyRestart?.piMessageCount ?? context.messages.length;
	// The user input the running child is answering, which a history restart
	// sends again: this prompt, then each deferred steer as its continuation runs.
	let unansweredRequest = historyRestart?.request ?? promptMessages;

	// Guard: a prompt with no usable content means the last context message
	// isn't a user message (or the batch was all-empty — joined batches turn ""
	// into "\n\n", so test the trimmed text, not truthiness). Should never
	// happen with the state stack fix — dump diagnostics if it does.
	if (!promptText.trim() && !promptBlocks) {
		diagDump("empty_prompt", {
			contextLength: context.messages.length,
			lastMsgRole,
			isReentrant,
			stackDepth: stackDepth(),
			activeQueryExists: ctx().activeQuery !== null,
			cursorBeforeSync,
			promptStart,
			promptRoles: promptMessages.map((m) => m.role).join(" "),
			sharedSession: (() => {
				const activeSession = getSharedSession();
				return activeSession ? { sessionId: activeSession.sessionId.slice(0, 8), cursor: activeSession.cursor } : null;
			})(),
			messageRoles: context.messages.map((m, i) => `[${i}]${m.role}`).join(" "),
		});
		// Recover: use a continuation prompt so the SDK doesn't send an empty text block
		promptText = "[continue]";
	}

	const prompt: string | AsyncIterable<SDKUserMessage> = promptBlocks
		? wrapPromptStream(promptBlocks)
		: promptText;
	const { queryOptions } = built;
	// Capture the request's context for its abort handler and deferred children.
	const abortCtx = ctx();
	const startScopedQuery = (input: typeof prompt, sdkOptions: typeof queryOptions, scope: ConnectorQueryScope) => {
		abortCtx.beginConnectorAttempt(scope.requiredServer);
		if (!scope.requiredServer) return { query: sdkQueryFactory({ prompt: input, options: sdkOptions }), required: undefined };
		// Use the store whose token proved Calendar's inventory. The Pi launch
		// may still carry an expired token in its environment on later turns.
		sdkOptions.env = { ...sdkOptions.env, CLAUDE_SECURESTORAGE_CONFIG_DIR: scope.requiredServer.credentialDir };
		delete sdkOptions.env.CLAUDE_CODE_OAUTH_TOKEN;
		let releaseInput: () => void;
		const inputReleased = new Promise<void>((resolve) => { releaseInput = resolve; });
		async function* keepControlOpen() {
			yield* typeof input === "string" ? wrapPromptStream(input) : input;
			// A single-string SDK query closes stdin as it sees the result.
			// Keep controls open until the consumer checks required MCP status.
			await inputReleased;
		}
		return {
			query: sdkQueryFactory({ prompt: keepControlOpen(), options: sdkOptions }),
			required: { name: scope.requiredServer.name, toolNamespace: scope.requiredServer.toolNamespace, releaseInput },
		};
	};
	if (resumeSessionId) queryOptions.resume = resumeSessionId;
	// A one-shot has no tools by design, so its empty set is not a gap to report.
	if (!built.bridgedToolsPresent && !piOneShot) reportToolBridgeGap(context.messages.length);

	debug("provider: fresh query",
		`model=${queryModel.id} requested=${model.id} msgs=${context.messages.length} tools=${mcpTools.length}`,
		`resume=${resumeSessionId?.slice(0, 8) ?? "none"} effort=${built.effort ?? "default"} account=${account?.label ?? "legacy"}`,
		"fallback=harness-default",
		() => `appendSys=${built.appendSystemPrompt} promptCtx=${built.promptContextLabels.join(",") || "none"} strictMcp=${built.strictMcpConfigEnabled} fastMode=${providerSettings.fastMode === true} connectors=${built.enableCloudMcp}`,
		`claudeExec=${claudeExecutablePreflight ? `${claudeExecutablePreflight.fileType}:${claudeExecutablePreflight.path}` : "sdk-default"}`,
		`prompt ${describePrompt(promptText, promptBlocks)}`);

	// 3. Start SDK query and claim it for this context
	let wasAborted = false;
	// The stream the post-teardown re-entry feeds: an account retry continues this
	// call's own stream, a history restart the callback stream that requested it.
	let reentryStream = stream;
	let streamIdleTimedOut = false;
	let retryRequested = false;
	let retryFailure: ClaudeAttemptFailure | undefined;
	const primary = startScopedQuery(prompt, queryOptions, connectorScope);
	const sdkQuery = primary.query;
	ctx().activeQuery = sdkQuery;
	let releaseTeardownWaiters: () => void;
	const teardownDone = new Promise<void>((resolve) => { releaseTeardownWaiters = resolve; });

	// 4. Set up consumption and abort handling.
	// Failure metadata from consumeQuery survives an iterator throw. The catch
	// below reuses it instead of re-classifying it; see the C5 note.
	const attemptFailure: { failure?: ClaudeAttemptFailure } = {};
	// A closed SDK transport need not settle its pending iterator read. The
	// request owns the stop promise across the original child and every replay.
	let stopConsumption: () => void;
	let releaseDeferredInventory: (() => void) | undefined;
	const consumptionStopped = new Promise<ConsumeQueryResult>((resolve) => {
		stopConsumption = () => {
			releaseDeferredInventory?.();
			resolve({});
		};
	});
	// A detached query has no claim on the shared session record, including
	// when the SDK reports an id for a session it did not persist.
	const persistSession = (next: SessionState | null): void => {
		if (abortCtx.detachedFromSharedSession) return;
		// A history replacement pi made while this query ran describes PI's
		// messages, not this query, so every record the query writes — this
		// turn's, a terminal failure's, a continuation's — has to keep it.
		// Dropping it lets the next sync resume history pi has thrown away, or
		// read the post-compaction context as a foreign conversation and run it
		// as a historyless one-shot. forceRotate rides along only while a
		// restart is pending, which is the case where a child was killed and may
		// still be flushing to the session jsonl.
		// Observed and not yet acted on, or already consumed into a pending
		// restart: both mean pi replaced the history after this query started.
		const restartPending = abortCtx.restartRequest !== null;
		const replaced = next && (abortCtx.piHistoryReplaced || restartPending)
			? { ...next, needsRebuild: true, ...(restartPending ? { forceRotate: true } : {}) }
			: next;
		setSharedSession(replaced && conversationFp ? { conversationFingerprint: conversationFp, ...replaced } : replaced);
	};
	const markRebuildForThisQuery = (opts: { forceRotate?: boolean } = {}): void => {
		if (abortCtx.detachedFromSharedSession) return;
		markSessionForRebuild(opts);
	};
	//  invariant: a deferred (mid-query) user message may be dropped only
	// LOUDLY — the cursor already advanced over it on the promise of replay.
	// Callers that keep a session record after a non-empty drop must persist it
	// with needsRebuild so the next turn re-imports the steers from Pi history.
	const dropDeferredUserMessages = (site: string, undelivered?: DeferredUserMessage): DeferredUserMessage[] => {
		const dropped = [...(undelivered !== undefined ? [undelivered] : []), ...abortCtx.deferredUserMessages];
		abortCtx.deferredUserMessages = [];
		if (dropped.length > 0) {
			diagDump("deferred_user_messages_dropped", summarizeDroppedUserMessages(site, dropped));
		}
		return dropped;
	};
	let accountFailureRecorded = false;
	const recordAttemptFailure = (failure: ClaudeAttemptFailure): void => {
		// Rate-limit failures carry rateLimitInfo and were already recorded via
		// router.recordRateLimit in consumeQuery.
		if (
			accountFailureRecorded || !account || !router || !failure.kind ||
			failure.rateLimitInfo || wasAborted || options?.signal?.aborted
		) return;
		safeRouterCall("recordFailure", () => router.recordFailure(account.profileId, failure.kind!, queryModel.id));
		accountFailureRecorded = true;
	};

	// Decide whether a classified failure may be replayed on the next profile.
	// Records the failure with the router either way (a post-output failure is
	// not replayable but the next prompt's routing should still avoid the
	// unhealthy account). The buffer's own committed flag backs up the context
	// flag in case the two ever disagree. Shared by the stream-idle watchdog and
	// the completion/error handlers below.
	const requestRotation = (failure: ClaudeAttemptFailure): boolean => {
		recordAttemptFailure(failure);
		const committed = abortCtx.committedOutput || attemptBuffer?.hasCommittedOutput === true;
		// Rotation retries re-enter streamClaudeAgentSdk from the outer promise
		// chain — an outermost-only path. A reentrant (subagent) query that fails
		// just fails; it must never queue a retry or burn a profile exclusion.
		const eligible = Boolean(!isReentrant && account && router && failure.kind && !committed && !wasAborted && !options?.signal?.aborted && rotationState.attempts < MAX_ROTATION_ATTEMPTS);
		debug("provider: account rotation decision", () => JSON.stringify({
			eligible,
			account: account?.label,
			kind: failure.kind,
			committedOutput: committed,
			wasAborted,
			signalAborted: options?.signal?.aborted === true,
			attempts: rotationState.attempts,
		}));
		if (!eligible || !account || !router || !failure.kind) return false;
		rotationState.excludedProfileIds.add(account.profileId);
		retryRequested = true;
		retryFailure = failure;
		attemptBuffer?.discard();
		abortCtx.currentPiStream = null;
		debug(`provider: rotating account after ${failure.kind}, from=${account.label}, attempt=${rotationState.attempts}`);
		return true;
	};

	const streamIdleTimeoutMs = streamIdleTimeoutMsFromEnv();
	const watchdogForChild = (child: typeof sdkQuery) => streamIdleTimeoutMs > 0
		? createStreamIdleWatchdog({
			getState: () => ({
				activeQuery: child,
				currentPiStream: abortCtx.currentPiStream,
				turnOutput: abortCtx.turnOutput,
				turnSawStreamEvent: abortCtx.turnSawStreamEvent,
				turnStarted: abortCtx.turnStarted,
			}),
			onTimeout: ({ idleMs, timeoutMs }) => {
				if (streamIdleTimedOut || wasAborted || options?.signal?.aborted) return;
				streamIdleTimedOut = true;
				dropDeferredUserMessages("stream-idle-timeout");
				markRebuildForThisQuery({ forceRotate: true });
				const errorMessage = buildStreamIdleTimeoutErrorMessage(timeoutMs);
				debug("provider: stream idle timeout", `model=${queryModel.id}`, `timeout=${timeoutMs}`, `idle=${idleMs}`);
				const idleFailure: ClaudeAttemptFailure = { kind: "network", message: errorMessage };
				// A managed attempt that went idle before ANY visible output can move
				// to the next profile instead of surfacing the timeout. The idle
				// specifics (needsRebuild/forceRotate, killing the child) stay here;
				// eligibility and retry bookkeeping are requestRotation's.
				if (requestRotation(idleFailure)) {
					abortSdkQuery(child);
					stopConsumption();
					return;
				}
				abortCtx.handledTerminalError = true;
				emitRateLimitEvent({
					idleMs,
					model: queryModel.id,
					provider: queryModel.provider,
					rateLimitType: "stream_idle",
					reason: "Claude Code stream idle timeout",
					retryAfterMs: STREAM_IDLE_BACKOFF_HINT_MS,
					source: "claude-bridge",
					status: "rejected",
					timeoutMs,
				});
				safeNotify(`${RATE_LIMIT_TOKEN} Claude stream idle timeout after ${formatDurationShort(timeoutMs)} — retrying via rate-limit backoff`, "warning");
				if (abortCtx.turnOutput) {
					abortCtx.turnOutput.stopReason = "error";
					abortCtx.turnOutput.errorMessage = errorMessage;
					Object.assign(abortCtx.turnOutput as AssistantMessage & Record<string, unknown>, {
						rateLimitType: "stream_idle",
						retryAfterMs: STREAM_IDLE_BACKOFF_HINT_MS,
						streamIdleTimeoutMs: timeoutMs,
					});
				}
				endCurrentStream(abortCtx, { type: "error", reason: "error", error: abortCtx.turnOutput! });
				abortSdkQuery(child);
				stopConsumption();
			},
			timeoutMs: streamIdleTimeoutMs,
		})
		: null;
	// The lane stays claimed between children, but only an SDK child can go
	// idle. Calendar inventory has its own deadline and shares request cancellation.
	const consumeAttempt = async ({ query: child, required }: typeof primary, failureBox?: { failure?: ClaudeAttemptFailure }): Promise<ConsumeQueryResult> => {
		const watchdog = watchdogForChild(child);
		try {
			if (watchdog) {
				activeStreamIdleWatchdogs.set(abortCtx, watchdog);
				watchdog.refresh();
			}
			return await Promise.race([
				consumeQuery(child, abortCtx, customToolNameToPi, queryModel, bridgeConfig, () => wasAborted || streamIdleTimedOut, recordBillingIdentity, account, router, failureBox, required),
				consumptionStopped,
			]);
		} finally {
			required?.releaseInput();
			watchdog?.dispose();
			activeStreamIdleWatchdogs.delete(abortCtx);
		}
	};
	// AbortSignal listeners run in the aborter's context. Keep this request's
	// lane and transcript owner when handling its interruption.
	const onAbort = AsyncResource.bind(() => {
		if (wasAborted) return;
		wasAborted = true;
		abortCtx.abortedQueryTeardown = teardownDone;
		// Prevent stale deferred messages from being replayed by parent on pop
		dropDeferredUserMessages("abort");
		reportToolResultMismatch(abortCtx, "abort", cwd, {
			expectedInterruption: true,
			forceRotate: true,
		});
		const drained = drainPendingToolCalls(abortCtx, "abort");
		if (drained > 0) debug(`provider: abort drained ${drained} waiting MCP handler(s) as errors`);
		abortCtx.pendingResults.clear();
		markRebuildForThisQuery({ forceRotate: true });
		abortCtx.handledTerminalError = true;
		// End Pi's live turn without waiting for the child to yield or throw.
		// A tool-use turn already delivered to Pi must not be rewritten.
		if (abortCtx.currentPiStream) surfaceFailure({ message: "Operation aborted" }, true);
		if (abortCtx.activeQuery !== null) abortSdkQuery(abortCtx.activeQuery);
		stopConsumption();
	});

	const surfaceFailure = (failure: ClaudeAttemptFailure | RequiredConnectorUnavailable, aborted = false): void => {
		abortCtx.abortedQueryTeardown = teardownDone;
		attemptBuffer?.commit();
		if ("rateLimitInfo" in failure && failure.rateLimitInfo) {
			// Managed rate-limit that will NOT rotate — this is the single place its
			// event + toast are emitted (the legacy path emitted inline instead).
			const info = failure.rateLimitInfo;
			const resetAt = rateLimitResetFromInfo(info);
			const resetAtMs = rateLimitResetMs(info);
			emitRateLimitEvent({
				model: queryModel.id, provider: queryModel.provider, rateLimitType: rateLimitTypeFromInfo(info),
				reason: failure.message, resetAt,
				...(Number.isFinite(resetAtMs) ? { resetAtMs } : {}),
				source: "claude-bridge", status: "rejected",
			});
			safeNotify(`${RATE_LIMIT_TOKEN} Claude ${failure.message} — resets ${formatResetTimestamp(resetAtMs ?? resetAt)}`, "warning");
		}
		if (abortCtx.turnOutput) {
			abortCtx.turnOutput.stopReason = aborted ? "aborted" : "error";
			abortCtx.turnOutput.errorMessage = failure.message;
			if (failure instanceof RequiredConnectorUnavailable) Object.assign(abortCtx.turnOutput, failure.streamDetails);
		}
		endCurrentStream(abortCtx, { type: "error", reason: aborted ? "aborted" : "error", error: abortCtx.turnOutput! });
	};
	activeTurns.set(abortCtx, { nonPersistent, abort: onAbort, teardownDone });
	if (options?.signal) {
		if (options.signal.aborted) onAbort();
		else options.signal.addEventListener("abort", onAbort, { once: true });
	}

	// Background consumer — runs until this attempt's query ends. Before any
	// visible output, a classified failure on a managed attempt is replayed once
	// on each remaining profile; after output/connector dispatch, replay is
	// forbidden and the failure surfaces.
	// The handlers below use the CAPTURED abortCtx, never the live ctx(): the two
	// only differ while a reentrant (subagent) context is pushed, and a parent
	// query CAN end in that window (abort, child process death throwing out of
	// the generator). Live-ctx handlers there mutated the subagent's turn state
	// and stream and skipped the parent's own teardown entirely.
	consumeAttempt(primary, attemptFailure)
		.then(async ({ capturedSessionId, failure }) => {
			debug(`provider: consumeQuery completed, stopReason=${abortCtx.turnOutput?.stopReason}, failure=${failure?.kind ?? "none"}, aborted=${wasAborted}`);
			if (abortCtx.restartRequest) {
				// The replacement query owns this turn's outcome. This one must not
				// surface its interruption, end a stream, or write the record: its
				// session id and cursor describe history Pi has replaced.
				debug("provider: query ended for a history restart; leaving the outcome to the replacement query");
				return;
			}
			if (streamIdleTimedOut) {
				dropDeferredUserMessages("stream-idle-timeout-completion");
				debug(`provider: stream idle timeout ${retryRequested ? "queued account rotation" : "already surfaced"}; skipping normal completion`);
				return;
			}

			// --- Abort detection in normal completion path ---
			if (wasAborted || options?.signal?.aborted) {
				markRebuildForThisQuery({ forceRotate: true });
				dropDeferredUserMessages("abort-completion");
				debug(`provider: abort detected, marked sharedSession needsRebuild + forceRotate`);
				if (!abortCtx.handledTerminalError) surfaceFailure({ message: "Operation aborted" }, true);
				return;
			}

			// --- Failure held by consumeQuery ---
			if (failure) {
				if (requestRotation(failure)) return;
				// Not replayable (legacy, post-output, unclassified, or attempts
				// exhausted): surface an explicit error — unless the usage-limit path
				// already did — and persist the session record: the child session
				// advanced through this query, so dropping it would force a full
				// rebuild next turn. But NEVER run the deferred-replay loop from
				// here — surfacing ended the Pi stream, so a continuation query's
				// output would be invisible while its tool side effects still
				// execute. Deferred user input is dropped LOUDLY, and when steers
				// were dropped the record is marked needsRebuild: the cursor already
				// advanced over them on the promise of replay, so a plain REUSE next
					// turn would silently lose them forever.
				if (!abortCtx.handledTerminalError) surfaceFailure(failure);
				const droppedSteers = dropDeferredUserMessages("terminal-failure");
				const activeSession = getSharedSession();
				const failedSessionId = capturedSessionId ?? activeSession?.sessionId;
				if (failedSessionId) {
					const cursor = Math.max(piMessageCount, abortCtx.latestCursor, activeSession?.cursor ?? 0);
					debug(`provider: terminal failure, persisting session=${failedSessionId.slice(0, 8)}, cursor=${cursor}, account=${account?.label ?? "legacy"}, droppedSteers=${droppedSteers.length}`);
					persistSession({ sessionId: failedSessionId, cursor, cwd, ...accountScope, ...(droppedSteers.length > 0 ? { needsRebuild: true } : {}) });
				}
				return;
			}

			// --- Capture session ID ---
			const activeSession = getSharedSession();
			const sessionId = capturedSessionId ?? activeSession?.sessionId;
			if (sessionId) {
				const cursor = Math.max(piMessageCount, abortCtx.latestCursor, activeSession?.cursor ?? 0);
				debug(`provider: query done, session=${sessionId.slice(0, 8)}, cursor=${cursor}, account=${account?.label ?? "legacy"}`);
				// Fresh record on purpose: a transient mid-turn needsRebuild/forceRotate
				// must not survive a completed query and force a rebuild next turn.
				// persistSession re-adds what a pi history replacement requires.
				persistSession({ sessionId, cursor, cwd, ...accountScope });
			}
			// The failure branch above returned, so reaching here means success.
			if (account && router) safeRouterCall("recordSuccess", () => router.recordSuccess(account.profileId, options?.sessionId));

			// --- Replay deferred user messages as continuation queries ---
			// Only for outermost queries — reentrant (subagent) queries leave
			// deferred messages for the parent to handle after it finishes.
			try {
				while (abortCtx.deferredUserMessages.length > 0 && !isReentrant && !wasAborted) {
					const steer = abortCtx.deferredUserMessages.shift()!;
					unansweredRequest = steer.messages;
					debug(`provider: replaying deferred user message: ${describePrompt(steer.text, steer.blocks)}`);
					abortCtx.resetTurnState(queryModel);
					abortCtx.resetToolTracking();

					// A foreign one-shot has no claim on the shared record: its steers
					// continue ITS OWN child session, never --resume the parent's.
					const resumeId = nonPersistent ? undefined : foreignContext ? capturedSessionId : getSharedSession()?.sessionId;
					if (!resumeId) {
						debug(`WARNING: no session to resume for deferred message, dropping`);
						// No record survives here (no session id), so the next turn
						// rebuilds from Pi history anyway — but the drop is still diagnosed.
						dropDeferredUserMessages("continuation-no-resume-id", steer);
						if (nonPersistent) surfaceFailure({ message: NON_PERSISTENT_STEER_ERROR });
						break;
					}

					let contQuery: typeof sdkQuery | undefined;
					try {
						const withConnectorScope = built.withConnectorScope;
						const pending = withConnectorScope ? prepareConnectors() : undefined;
						let inventory: ConnectorInventoryRead | undefined;
						if (pending) {
							releaseDeferredInventory = pending.release;
							stopDeferredConnectorWait.set(abortCtx, stopConsumption);
							try {
								inventory = await Promise.race([pending.result, consumptionStopped.then(() => undefined)]);
							} finally {
								pending.release();
								releaseDeferredInventory = undefined;
								stopDeferredConnectorWait.delete(abortCtx);
							}
						}
						if ((pending && inventory === undefined) || abortCtx.restartRequest || wasAborted || streamIdleTimedOut) break;
						const scope = resolveReplayConnectors(inventory, withConnectorScope !== undefined);
						const scoped = withConnectorScope ? withConnectorScope(scope) : built;
						const contOptions = { ...scoped.queryOptions, resume: resumeId, ...makeCliDebugOptions("continuation") };
						// Replay image blocks as blocks rather than plain text.
						const attempt = startScopedQuery(steer.blocks ? wrapPromptStream(steer.blocks) : steer.text, contOptions, scope);
						contQuery = attempt.query;
						abortCtx.activeQuery = contQuery;
						debug(`provider: continuation query, model=${queryModel.id}, resume=${resumeId.slice(0, 8)}, account=${account?.label ?? "legacy"}, prompt ${describePrompt(steer.text, steer.blocks)}`);

						const continuation = await consumeAttempt(attempt);
						// Superseded: the restart killed this attempt, so its end is not
						// an outcome to record. The replacement carries this steer and
						// the remaining ones as its live prompt.
						if (abortCtx.restartRequest || wasAborted || streamIdleTimedOut) break;
						if (continuation.failure) {
							// Continuations never rotate: the original prompt already
							// committed on this account.
							recordAttemptFailure(continuation.failure);
							if (!abortCtx.handledTerminalError) surfaceFailure(continuation.failure);
							// The shifted steer may never have reached the child, and any
							// remaining ones certainly did not — the record must rebuild so
							// they re-import from Pi history.
							if (dropDeferredUserMessages("continuation-failure", steer).length > 0) {
								markRebuildForThisQuery();
							}
							break;
						}
						const activeSession = getSharedSession();
						const sid = continuation.capturedSessionId ?? activeSession?.sessionId;
						if (sid) {
							persistSession({ sessionId: sid, cursor: activeSession?.cursor ?? 0, cwd, ...accountScope });
						}
					} catch (contError) {
						// Killing the child can throw out of its iterator; that is this
						// restart's own doing, not an attempt failure to charge to the
						// account or a reason to drop input the rebuild carries.
						if (abortCtx.restartRequest || wasAborted || streamIdleTimedOut) break;
						if (contError instanceof RequiredConnectorUnavailable) {
							surfaceFailure(contError);
							dropDeferredUserMessages("continuation-required-connector", steer);
							markRebuildForThisQuery();
							break;
						}
						debug(`provider: continuation query error:`, contError);
						const continuationFailure: ClaudeAttemptFailure = {
							kind: classifyClaudeFailure(contError),
							message: contError instanceof Error ? contError.message : String(contError),
						};
						recordAttemptFailure(continuationFailure);
						if (!abortCtx.handledTerminalError) surfaceFailure(continuationFailure);
						// Apply the same rebuild rule as the failure branch above.
						if (dropDeferredUserMessages("continuation-error", steer).length > 0) {
							markRebuildForThisQuery();
						}
						break;
					} finally {
						contQuery?.close();
					}
				}
			} finally {
				// Guarantees restoration even if contQuery() throws synchronously
				abortCtx.activeQuery = sdkQuery;
			}

			// Publish the same teardown wait used on abort before the caller's
			// terminal result can release its next request.
			abortCtx.abortedQueryTeardown = teardownDone;
			finalizeCurrentStream(abortCtx.turnOutput?.stopReason, abortCtx);
		})
		.catch((error) => {
			debug(`provider: query error, model=${queryModel.id}, aborted=${Boolean(options?.signal?.aborted)}, error=`, error);
			if (abortCtx.restartRequest) {
				// Killed for the restart: the replacement query surfaces the outcome.
				debug("provider: query error while a history restart was pending; suppressed");
				return;
			}
			const suppressDuplicateError = abortCtx.handledTerminalError || (streamIdleTimedOut && !retryRequested);
			if (wasAborted || options?.signal?.aborted) {
				markRebuildForThisQuery({ forceRotate: true });
			}
			// a record kept past this error with steers behind its cursor
			// must rebuild so they re-import from Pi history. (The non-abort
			// surface path below replaces the record with null, which rebuilds too.)
			if (dropDeferredUserMessages("query-error").length > 0) {
				markRebuildForThisQuery();
			}
			if (suppressDuplicateError || retryRequested) {
				debug("provider: suppressing duplicate query error after terminal handling");
				return;
			}
			if (error instanceof RequiredConnectorUnavailable) {
				markRebuildForThisQuery();
				surfaceFailure(error);
				return;
			}
			// Prefer the failure metadata consumeQuery held before the throw: a
			// rejected rate_limit_event followed by the iterator throwing was
			// re-classified here WITHOUT its rateLimitInfo, so recordAttemptFailure
			// recorded a second failure on top of the recordRateLimit the event
			// already taught the router — a double-counted cooldown.
			const failure: ClaudeAttemptFailure = attemptFailure.failure?.rateLimitInfo
				? attemptFailure.failure
				: {
					kind: classifyClaudeFailure(error),
					message: error instanceof Error ? error.message : String(error),
				};
			if (requestRotation(failure)) return;
			if (!wasAborted && !options?.signal?.aborted) persistSession(null);
			surfaceFailure(failure, Boolean(options?.signal?.aborted));
		})
		.finally(() => {
			activeTurns.delete(abortCtx);
			if (options?.signal) options.signal.removeEventListener("abort", onAbort);
			const cause = toolCallDrainCause({ wasAborted, signalAborted: options?.signal?.aborted, streamIdleTimedOut });
			teardownQuery(abortCtx, sdkQuery, cause, cwd, isReentrant);
			closeSdkQuery(sdkQuery);
			abortCtx.abortedQueryTeardown = null;
			releaseTeardownWaiters();
		})
		.then(async () => {
			// --- History restart re-entry ---
			// Runs AFTER teardown, like the account retry below: the replacement is
			// a fresh outermost query over Pi's new context, and its events belong to
			// the callback that observed the replacement, not to this one.
			const restart = abortCtx.restartRequest;
			if (restart) {
				abortCtx.restartRequest = null;
				reentryStream = restart.stream;
				if (wasAborted || options?.signal?.aborted || restart.options?.signal?.aborted) {
					// The request died between the restart and this teardown: rebuilding
					// the session and spawning a child the fresh-query path kills on the
					// same signal buys nothing. Terminate the callback's stream instead.
					debug("provider: abort before the history restart — terminating the stream without restarting");
					// A message of its own, never the context's turn output: that is the
					// pre-compaction turn pi already holds, whose tools really ran, or,
					// once teardown released the context, the turn of a prompt that
					// waited on that teardown.
					reentryStream.push({ type: "error", reason: "aborted", error: failedTurnOutput(restart.model, "aborted", "Operation aborted") });
					reentryStream.end();
					return;
				}
				// Carried into the replacement's prompt, which pi's history may not hold.
				const pending = [...unansweredRequest, ...abortCtx.deferredUserMessages.flatMap((steer) => steer.messages)];
				const replacement = historyRestartCall(restart, pending);
				debug(`provider: restarting query on replaced history, ${restart.context.messages.length} pi message(s), ${replacement.context.messages.length - restart.context.messages.length} added`);
				for await (const event of streamClaudeAgentSdk(restart.model, replacement.context, replacement.options, refreshAvailability)) reentryStream.push(event);
				reentryStream.end();
				return;
			}
			// --- Account retry re-entry ---
			// Runs AFTER teardown so the failed attempt's query state is fully
			// released. The recursive call re-enters the fresh-query path with the
			// rotation state carrying the excluded profiles; its events forward
			// into this attempt's still-unstarted Pi stream.
			if (!retryRequested) return;
			if (wasAborted || options?.signal?.aborted) {
				// An abort landed AFTER rotation was queued: requestRotation already
				// discarded the attempt buffer and nulled currentPiStream, and only
				// the retry loop below would have ended the outer stream. Skipping
				// the retry without terminating here left the consumer hanging on a
				// stream that never ends.
				debug("provider: abort after queued account retry — terminating stream without retrying");
				// Teardown released the context, which a prompt that waited on it
				// may already own: the discarded attempt's message is not this one.
				reentryStream.push({ type: "error", reason: "aborted", error: failedTurnOutput(model, "aborted", "Operation aborted") });
				reentryStream.end();
				return;
			}
			debug(() => `provider: starting account retry after ${retryFailure?.kind ?? "failure"}; excluded=${[...rotationState.excludedProfileIds].join(",")}`);
			const retryStream = streamClaudeAgentSdk(model, context, {
				...(options ?? {}),
				[ROTATION_STATE_KEY]: rotationState,
			} as BridgeStreamOptions, refreshAvailability);
			// End exactly once per outcome. Ending in a `finally` ran on
			// the throw path too, BEFORE the .catch below could push its error
			// event — and EventStream.push is a silent no-op after end, so a failed
			// rotation ended the turn with no error event at all. Success ends
			// here; every throw ends in the .catch, after the error is pushed.
			for await (const event of retryStream) reentryStream.push(event);
			reentryStream.end();
		})
		.catch((error) => {
			debug("provider: re-entry pipeline failed:", error);
			// A throw BEFORE the re-entry ran — teardown, or closing the stale query
			// — skips it, leaving reentryStream on this call's own stream, which has
			// already ended, while pi still waits on the callback stream the restart
			// was meant to feed. Take that request over so the failure reaches the
			// stream pi is holding, and clear it so nothing stale outlives this chain.
			const restart = abortCtx.restartRequest;
			if (restart) {
				abortCtx.restartRequest = null;
				reentryStream = restart.stream;
			}
			// Same reason as the abort branch above: the context's turn output is a
			// turn pi already holds or one a later query owns.
			reentryStream.push({ type: "error", reason: "error", error: failedTurnOutput(restart?.model ?? model, "error", error instanceof Error ? error.message : String(error)) });
			reentryStream.end();
		})
		// After teardown and any retry pipeline: nothing else reads this lane.
		.finally(releaseEphemeralLane);

	return stream;
}

// --- Extension registration ---

export default function (pi: ExtensionAPI) {
	// Disable non-essential Claude Code traffic (update checks, MCP registry, telemetry)
	process.env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = "1";

	const config = loadConfig(process.cwd());
	debug("loadConfig:", () => JSON.stringify(config));
	// Registered before the disabled early return: a bridge switched off by
	// claude-bridge.json is exactly when the settings editor has to show where
	// that value came from.
	registerExternalConfigResolver();
	registerBridgeCommands(pi);
	if (config.enabled === false) {
		debug("provider: disabled by configuration");
		return;
	}
	const registration: ProviderRegistration = {};
	const closeCatalogSession = () => {
		const session = registration.session;
		if (!session) return;
		registration.session = undefined;
		session.unregisterCleanup?.();
		session.owner.release();
		liveRegistrations -= 1;
		session.lifetime.abort();
	};
	// Publish the reciprocal account-host service (a local /usage probe) for the
	// companion account manager. Primary instance only — a subagent reload must
	// not swap the owner from under an in-flight probe.
	if (claimPrimaryInstance()) {
		const host = globalThis as Record<symbol, any>;
		host[CLAUDE_BRIDGE_ACCOUNT_HOST_SYMBOL] = BRIDGE_ACCOUNT_HOST;
		// Published beside it so a reader finds a store that answers "no login
		// confirmed yet" rather than nothing at all, and so both are owned by
		// the same instance.
		host[CLAUDE_BILLING_IDENTITY_SYMBOL] = BRIDGE_BILLING_IDENTITY;
	}

	installSettingsCacheRefresh(pi);
	pi.on("session_start", (event, ctx) => runInRequestLane(ctx.sessionManager.getSessionId(), () => {
		const { sessionManager } = ctx;
		const sessionId = sessionManager.getSessionId();
		recordProjectTrust(ctx);
		closeCatalogSession();
		const lifetime = new AbortController();
		const owner = retainSessionOwner(sessionId, pi, ctx.ui);
		registration.session = {
			id: sessionId,
			cwd: ctx.cwd,
			modelId: ctx.model?.provider === PROVIDER_ID ? ctx.model.id : "default",
			projectTrusted: ctx.isProjectTrusted?.() === true,
			modelRegistry: ctx.modelRegistry && new WeakRef(ctx.modelRegistry),
			lifetime,
			owner,
		};
		liveRegistrations += 1;
		recordStartedLane(sessionManager, sessionId, () => {
			if (registration.session?.lifetime !== lifetime) return;
			closeCatalogSession();
			if (liveRegistrations === 0) releaseProviderTokens("session teardown");
		});
		// Pi invalidates the runner before AgentSession.dispose() broadcasts
		// resource cleanup. Reading an unregistered flag only tests that runner's
		// validity, so a live runner with the same transcript ID stays open.
		registration.session.unregisterCleanup = piAi.registerSessionResourceCleanup?.((disposedSessionId) => {
			if (disposedSessionId !== sessionId || registration.session?.lifetime !== lifetime) return;
			try {
				pi.getFlag("claude-bridge-dispose-probe");
			} catch {
				disposeSession(sessionManager);
			}
		});
		if (event.reason === "new" || event.reason === "resume" || event.reason === "fork") {
			const activeSession = getSharedSession();
			debug(`session_start:${event.reason}: clearing session ${activeSession?.sessionId?.slice(0, 8) ?? "none"}`);
			setSharedSession(null);
		}
		// Note: "fork" intentionally omitted from restoration. createBranchedSession
		// copies the parent's persisted bridge entries into the fork; restoring from
		// them would --resume the parent's Claude jsonl and leak conversation past the
		// fork point. Letting the first fork turn rebuild is the correct path.
		runWithSessionOwner(owner, () => {
			if (event.reason === "startup" || event.reason === "resume") restoreSharedSessionFromPi(ctx);
			// Recheck credentials after login/logout, without waiting for /reload.
			applyProviderRegistration(pi, registration, `session_start:${event.reason}`);
		});
	}));
	function disposeSession(sessionManager: ExtensionContext["sessionManager"]): void {
		const startedLane = takeStartedLane(sessionManager);
		const sessionId = startedLane ?? sessionManager.getSessionId();
		cancelScheduledSessionPersistence(sessionManager);
		if (startedLane === undefined && liveRegistrations === 0) releaseProviderTokens("session teardown");
		if (hasLiveLaneOwner(sessionId)) return;
		deleteSharedSessionLane(sessionId);
		deleteQueryLane(sessionId);
		deleteBillingIdentityLane(sessionId);
		setSessionConnectorScope(sessionId, "account-default");
	}
	pi.on("session_shutdown", (_event, ctx) => disposeSession(ctx.sessionManager));
	pi.on("before_provider_headers", ({ headers }) => {
		const owner = registration.session?.owner;
		if (owner) recordRequestOwner(headers, owner);
	});
	pi.on("model_select", ({ model }) => {
		if (registration.session) registration.session.modelId = model.provider === PROVIDER_ID ? model.id : "default";
	});
	const inSession = <T>(ctx: ExtensionContext, callback: () => T): T =>
		runWithSessionOwner(registration.session?.owner, () => runInRequestLane(ctx.sessionManager.getSessionId(), callback));
	pi.on("message_end", (event, ctx) => inSession(ctx, () => {
		const message = (event as { message?: AssistantMessage }).message;
		if (message?.role === "assistant" && message.provider === PROVIDER_ID) schedulePersistSharedSession(ctx);
	}));

	// Both events replace pi's messages array out from under the bridge; see
	// onPiHistoryReplaced for what that forces.
	pi.on("session_compact", (_event, ctx) => inSession(ctx, () => onPiHistoryReplaced("session_compact")));
	pi.on("session_tree", (_event, ctx) => inSession(ctx, () => onPiHistoryReplaced("session_tree")));

	// --- Provider ---
	//
	// Native registration (pi >=0.81): register unconditionally; the provider's
	// own auth check/resolve report whether Claude credentials exist, so pi
	// hides claude-bridge models while no account is connected and shows them
	// when one appears. session_start and pre-spawn re-upsert the provider to
	// force pi's availability recompute at those boundaries.
	//
	// applyProviderRegistration also claims the primary-instance token (first
	// load wins) and enforces the multi-instance guard: a non-primary subagent
	// reload always no-ops, so it never overwrites the parent's streamSimple nor
	// steals ownership. See PRIMARY_INSTANCE_KEY / ACTIVE_STREAM_SIMPLE_KEY.
	applyProviderRegistration(pi, registration, "load");
}
