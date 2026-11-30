// Pi retry classification consumes HTTP status prefixes in errorMessage.
// withHttpStatusPrefix preserves an existing HTTP <status> prefix verbatim.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import type { Dispatcher } from "undici";
import { access } from "node:fs/promises";
import { arch, platform, release } from "node:os";
import { dirname, join, normalize, relative } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { constants as zlibConstants, zstdCompress } from "node:zlib";
import { glyphs, treeGlyph } from "./glyphs.js";
import { loadSettings } from "./settings.js";
import { saveBase64Image } from "./utils/images.js";
import { Box, Container, getCapabilities, Image, Spacer, Text, type Component } from "@earendil-works/pi-tui";
import { ImagePreviewCache, makeCachedImagePreview, type CachedImagePreview } from "./image-preview-cache.js";
import {
	createAssistantMessageEventStream,
	appendAssistantMessageDiagnostic,
	clampThinkingLevel,
	createAssistantMessageDiagnostic,
	type Api,
	type AssistantMessage,
	type AssistantMessageEventStream,
	type Context,
	type Model,
	type SimpleStreamOptions,
} from "@earendil-works/pi-ai";
import * as piAi from "@earendil-works/pi-ai";
import type { ResponseCreateParamsStreaming } from "openai/resources/responses/responses.js";
import {
	createGrammarToolInputProperties,
	convertResponsesMessages,
	convertResponsesTools,
	declaredTools,
	getResponsesToolSupport,
	isTranscript,
	prepareResponsesPrompt,
	processResponsesStream,
	resolveRequestTranscript,
	resolveTranscriptTools,
	splitDeferredTools,
} from "./providers/openai-responses-shared.js";

const DEFAULT_CODEX_BASE_URL = "https://chatgpt.com/backend-api";
const JWT_CLAIM_PATH = "https://api.openai.com/auth";
export const IMAGE_SAVE_DISPLAY_MESSAGE_TYPE = "codex-image-generation-display";
export const WEB_SEARCH_ACTIVITY_MESSAGE_TYPE = "codex-web-search-activity";
const OPENAI_CODEX_IMAGE_DIR = ".pi/openai-codex-images";
const OPENAI_CODEX_LATEST_IMAGE_NAME = "latest.png";
const MAX_RETRIES = 3;
const BASE_DELAY_MS = 1000;
const SSE_RESPONSE_HEADER_TIMEOUT_MS = 20_000;
const HTTP_IDLE_TIMEOUT_MS = 300_000;
const WEBSOCKET_CONNECT_TIMEOUT_MS = 15_000;
const CODEX_TOOL_CALL_PROVIDERS = new Set(["openai", "openai-codex", "opencode"]);
const WEBSOCKET_CONNECTION_LIMIT_REACHED_CODE = "websocket_connection_limit_reached";
const CODEX_RESPONSE_STATUSES = new Set(["completed", "incomplete", "failed", "cancelled", "queued", "in_progress"]);
const OPENAI_BETA_RESPONSES_WEBSOCKETS = "responses_websockets=2026-02-06";
const SESSION_WEBSOCKET_CACHE_TTL_MS = 5 * 60 * 1000;
// The server closes a socket after 60 minutes, even mid-response. New requests open a
// fresh socket after 45 minutes, leaving 15 minutes for a long response.
const SESSION_WEBSOCKET_MAX_AGE_MS = 45 * 60 * 1000;
// The Responses API rejects max_output_tokens below 16 (earendil-works/pi#6265).
const MIN_OUTPUT_TOKENS = 16;
const REQUEST_COMPRESSION_ZSTD_LEVEL = 3;
const OPENAI_PROMPT_CACHE_KEY_MAX_LENGTH = 64;
const PREVIOUS_RESPONSE_NOT_FOUND_CODE = "previous_response_not_found";
const dynamicImport = (specifier: string) => import(specifier);

let lastUuidV7Timestamp = -Infinity;
let uuidV7Sequence = 0;

export async function getEnvApiKeyCompat(
	provider: string,
	deps: { root?: any; loadCompat?: () => Promise<any> } = {},
): Promise<string | undefined> {
	const rootGetEnvApiKey = (deps.root ?? piAi as any).getEnvApiKey;
	if (typeof rootGetEnvApiKey === "function") return rootGetEnvApiKey(provider);
	const compat = deps.loadCompat ? await deps.loadCompat() : await dynamicImport("@earendil-works/pi-ai/compat") as any;
	return typeof compat.getEnvApiKey === "function" ? compat.getEnvApiKey(provider) : undefined;
}

/** The User-Agent Pi below 1.4.0 sends. Delete once no supported Pi host is below 1.4.0. */
export function buildCodexUserAgent(): string {
	return `pi (${platform()} ${release()}; ${arch()})`;
}

/**
 * Codex expects an originator on every request; the User-Agent and any attribution
 * headers come from Pi's client identity. Model and caller headers override both.
 */
function codexIdentityHeaders(model: { provider: string; baseUrl: string }, identity: unknown): Record<string, string> {
	const getIdentityHeaders = (piAi as { getIdentityHeaders?: (target: { provider: string; baseUrl: string }, identity?: unknown) => Record<string, string> }).getIdentityHeaders;
	return { originator: "pi", ...(getIdentityHeaders ? getIdentityHeaders(model, identity) : { "User-Agent": buildCodexUserAgent() }) };
}

/** Compresses on the libuv thread pool; null sends the body uncompressed. */
export function compressRequestBodyZstd(bodyJson: string): Promise<Uint8Array | null> {
	return new Promise((resolve) => {
		zstdCompress(bodyJson, { params: { [zlibConstants.ZSTD_c_compressionLevel]: REQUEST_COMPRESSION_ZSTD_LEVEL } }, (error, compressed) => {
			resolve(error ? null : new Uint8Array(compressed.buffer, compressed.byteOffset, compressed.byteLength));
		});
	});
}

interface SavedGeneratedImage {
	absolutePath: string;
	relativePath: string;
	latestAbsolutePath: string;
	latestRelativePath: string;
	responseId: string | undefined;
	callId: string;
	outputFormat: string;
	imageModel?: string;
	revisedPrompt?: string;
}

interface ImageDisplayMessageDetails {
	savedImages: SavedGeneratedImage[];
}

interface PendingImageDisplay {
	savedImage: SavedGeneratedImage;
	imageData: { data: string; mimeType: string };
}

interface QueuedImageActivity extends PendingImageDisplay {
	kind: "image";
}

interface SurfacedWebSearch {
	callId: string;
	status?: string;
	query?: string;
	queries: string[];
	sources: Array<{ title?: string; url: string }>;
}

interface QueuedWebSearchActivity {
	kind: "web-search";
	search: SurfacedWebSearch;
}

type PendingActivity = QueuedImageActivity | QueuedWebSearchActivity;

interface WebSocketLike {
	readyState?: number;
	send(data: string): void;
	close(code?: number, reason?: string): void;
	addEventListener(type: string, listener: (event: unknown) => void): void;
	removeEventListener(type: string, listener: (event: unknown) => void): void;
}

interface WebSocketConstructorLike {
	new (url: string, options?: { headers?: Record<string, string>; dispatcher?: unknown } | string | string[]): WebSocketLike;
}

interface SessionWebSocketCacheEntry {
	socket: WebSocketLike;
	busy: boolean;
	createdAt: number;
	idleTimer?: ReturnType<typeof setTimeout>;
	continuation?: CachedWebSocketContinuationState;
}

interface AcquiredWebSocket {
	socket: WebSocketLike;
	entry?: SessionWebSocketCacheEntry;
	reused: boolean;
	release: (options?: { keep?: boolean }) => void;
}

interface CachedWebSocketContinuationState {
	lastRequestBody: ResponsesBody;
	lastResponseId: string;
	lastResponseItems: unknown[];
}

const workspaceRootCache = new Map<string, Promise<string>>();

interface ResponsesBody {
	model: string;
	store: boolean;
	stream: boolean;
	previous_response_id?: string;
	input: unknown[];
	max_output_tokens?: number;
	text: { verbosity: string };
	include: string[];
	prompt_cache_key?: string;
	tool_choice: "auto" | "none" | "required";
	parallel_tool_calls: boolean;
	temperature?: number;
	service_tier?: string;
	tools?: unknown[];
	reasoning?: {
		effort: string;
		summary?: string;
	};
	[key: string]: unknown;
}

interface ResponseEnvelope {
	id?: string;
	status?: string;
	usage?: {
		input_tokens?: number;
		output_tokens?: number;
		total_tokens?: number;
		input_tokens_details?: { cached_tokens?: number; cache_write_tokens?: number };
	};
	service_tier?: string;
	error?: { message?: string };
	[key: string]: unknown;
}

type ServiceTier = ResponseCreateParamsStreaming["service_tier"];

const websocketSessionCache = new Map<string, SessionWebSocketCacheEntry>();

class NonRetryableProviderError extends Error {}

const HTTP_STATUS_MESSAGE_PREFIX = /^HTTP\s+\d{3}(?::|\b)/i;

interface StreamEventShape {
	type?: string;
	response?: ResponseEnvelope;
	item?: {
		id?: string;
		type?: string;
		result?: string | null;
		output_format?: string;
		revised_prompt?: string;
		status?: string;
		[key: string]: unknown;
	};
	code?: string;
	message?: string;
	[key: string]: unknown;
}

function sanitizeFilePart(value: string | undefined, fallback: string): string {
	const trimmed = (value ?? "").trim();
	if (!trimmed) return fallback;
	return trimmed.replace(/[^a-zA-Z0-9._-]+/g, "-");
}

function shortenFilePart(value: string | undefined, fallback: string): string {
	const safe = sanitizeFilePart(value, fallback);
	const match = /^([a-zA-Z]+_)(.+)$/.exec(safe);
	const prefix = match?.[1] ?? "";
	const body = match?.[2] ?? safe;
	if (body.length <= 12) return `${prefix}${body}`;
	return `${prefix}${body.slice(0, 8)}-${body.slice(-4)}`;
}

function normalizeImageOutputFormat(value: string | undefined): string {
	const format = (value ?? "png").toLowerCase();
	return format === "png" || format === "jpg" || format === "jpeg" || format === "webp" ? format : "png";
}

function shortHash(str: string): string {
	let h1 = 0xdeadbeef;
	let h2 = 0x41c6ce57;
	for (let i = 0; i < str.length; i++) {
		const ch = str.charCodeAt(i);
		h1 = Math.imul(h1 ^ ch, 2654435761);
		h2 = Math.imul(h2 ^ ch, 1597334677);
	}
	h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
	h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
	return (h2 >>> 0).toString(36) + (h1 >>> 0).toString(36);
}

async function pathExists(value: string): Promise<boolean> {
	try {
		await access(value);
		return true;
	} catch {
		return false;
	}
}

async function resolveWorkspaceRoot(cwd: string): Promise<string> {
	const normalizedCwd = normalize(cwd);
	const cached = workspaceRootCache.get(normalizedCwd);
	if (cached) return cached;

	const promise = (async () => {
		let current = normalizedCwd;
		while (true) {
			if (await pathExists(join(current, ".git"))) {
				return current;
			}
			const parent = dirname(current);
			if (parent === current || parent === ".") {
				return normalizedCwd;
			}
			current = parent;
		}
	})();

	workspaceRootCache.set(normalizedCwd, promise);
	return promise;
}

export function getOpenAICodexImageDirectory(cwd: string): string {
	return join(cwd, OPENAI_CODEX_IMAGE_DIR);
}

export function getOpenAICodexImagePath(cwd: string, responseId: string | undefined, callId: string, outputFormat?: string): string {
	const ext = normalizeImageOutputFormat(outputFormat);
	const safeCallId = shortenFilePart(callId, "image");
	const safeResponseId = shortenFilePart(responseId, "response");
	return join(getOpenAICodexImageDirectory(cwd), `${safeCallId}-${safeResponseId}.${ext}`);
}

export function getOpenAICodexLatestImagePath(cwd: string): string {
	return join(getOpenAICodexImageDirectory(cwd), OPENAI_CODEX_LATEST_IMAGE_NAME);
}

export function buildGeneratedImageDisplayText(savedImage: SavedGeneratedImage, options?: { expanded?: boolean }): string {
	const lines: string[] = [];
	if (options?.expanded && savedImage.revisedPrompt) {
		lines.push(`Prompt: ${savedImage.revisedPrompt}`);
	}
	lines.push(`File: ${savedImage.relativePath}`);
	return lines.join("\n");
}

export async function saveOpenAICodexGeneratedImage(
	cwd: string,
	image: { responseId?: string; callId: string; result: string; outputFormat?: string; imageModel?: string; revisedPrompt?: string },
): Promise<SavedGeneratedImage> {
	const workspaceRoot = await resolveWorkspaceRoot(cwd);
	const outputFormat = normalizeImageOutputFormat(image.outputFormat);
	const saved = await saveBase64Image({
		base64: image.result,
		callId: image.callId,
		cwd,
		format: outputFormat,
		responseId: image.responseId,
		settings: loadSettings(cwd),
	});
	const absolutePath = saved.path;
	const latestAbsolutePath = saved.latestPath ?? getOpenAICodexLatestImagePath(workspaceRoot);

	const relativeFilePath = relative(workspaceRoot, absolutePath);
	const latestRelativeFilePath = relative(workspaceRoot, latestAbsolutePath);
	const relativePathValue = relativeFilePath && !relativeFilePath.startsWith("..") ? relativeFilePath : absolutePath;
	const latestRelativePathValue =
		latestRelativeFilePath && !latestRelativeFilePath.startsWith("..") ? latestRelativeFilePath : latestAbsolutePath;

	return {
		absolutePath,
		relativePath: relativePathValue,
		latestAbsolutePath,
		latestRelativePath: latestRelativePathValue,
		responseId: image.responseId,
		callId: image.callId,
		outputFormat,
		imageModel: image.imageModel,
		revisedPrompt: image.revisedPrompt,
	};
}

function extractAccountId(token: string): string {
	try {
		const parts = token.split(".");
		if (parts.length !== 3) throw new Error("Invalid token");
		const payload = JSON.parse(Buffer.from(parts[1] ?? "", "base64").toString("utf8"));
		const accountId = payload?.[JWT_CLAIM_PATH]?.chatgpt_account_id;
		if (!accountId) throw new Error("No account ID in token");
		return accountId;
	} catch {
		throw new Error("Failed to extract accountId from token");
	}
}

function resolveCodexUrl(baseUrl: string | undefined): string {
	const raw = baseUrl && baseUrl.trim().length > 0 ? baseUrl : DEFAULT_CODEX_BASE_URL;
	const normalized = raw.replace(/\/+$/, "");
	if (normalized.endsWith("/codex/responses")) return normalized;
	if (normalized.endsWith("/codex")) return `${normalized}/responses`;
	return `${normalized}/codex/responses`;
}

function resolveCodexWebSocketUrl(baseUrl: string | undefined): string {
	const url = new URL(resolveCodexUrl(baseUrl));
	if (url.protocol === "https:") url.protocol = "wss:";
	if (url.protocol === "http:") url.protocol = "ws:";
	return url.toString();
}

function headersToRecord(headers: Headers): Record<string, string> {
	return Object.fromEntries(headers.entries());
}

function fillRandomBytes(bytes: Uint8Array<ArrayBuffer>): void {
	if (globalThis.crypto?.getRandomValues) {
		globalThis.crypto.getRandomValues(bytes);
		return;
	}
	for (let index = 0; index < bytes.length; index++) bytes[index] = Math.floor(Math.random() * 256);
}

export function createCodexRequestId(): string {
	const random = new Uint8Array(16);
	fillRandomBytes(random);
	const timestamp = Date.now();
	if (timestamp > lastUuidV7Timestamp) {
		uuidV7Sequence = random[6]! * 0x1000000 + random[7]! * 0x10000 + random[8]! * 0x100 + random[9]!;
		lastUuidV7Timestamp = timestamp;
	} else {
		uuidV7Sequence = (uuidV7Sequence + 1) >>> 0;
		if (uuidV7Sequence === 0) lastUuidV7Timestamp++;
	}

	const bytes = new Uint8Array(16);
	bytes[0] = (lastUuidV7Timestamp / 0x10000000000) & 0xff;
	bytes[1] = (lastUuidV7Timestamp / 0x100000000) & 0xff;
	bytes[2] = (lastUuidV7Timestamp / 0x1000000) & 0xff;
	bytes[3] = (lastUuidV7Timestamp / 0x10000) & 0xff;
	bytes[4] = (lastUuidV7Timestamp / 0x100) & 0xff;
	bytes[5] = lastUuidV7Timestamp & 0xff;
	bytes[6] = 0x70 | ((uuidV7Sequence >>> 28) & 0x0f);
	bytes[7] = (uuidV7Sequence >>> 20) & 0xff;
	bytes[8] = 0x80 | ((uuidV7Sequence >>> 14) & 0x3f);
	bytes[9] = (uuidV7Sequence >>> 6) & 0xff;
	bytes[10] = ((uuidV7Sequence & 0x3f) << 2) | (random[10]! & 0x03);
	bytes.set(random.slice(11), 11);
	const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0"));
	return `${hex.slice(0, 4).join("")}-${hex.slice(4, 6).join("")}-${hex.slice(6, 8).join("")}-${hex.slice(8, 10).join("")}-${hex.slice(10, 16).join("")}`;
}

export function clampOpenAIPromptCacheKey(key: string | undefined): string | undefined {
	if (key === undefined) return undefined;
	const chars = Array.from(key);
	return chars.length <= OPENAI_PROMPT_CACHE_KEY_MAX_LENGTH
		? key
		: chars.slice(0, OPENAI_PROMPT_CACHE_KEY_MAX_LENGTH).join("");
}

function buildBaseCodexHeaders(
	defaultHeaders: Record<string, string>,
	modelHeaders: Record<string, string | null | undefined> | undefined,
	additionalHeaders: Record<string, string | null | undefined> | undefined,
	accountId: string,
	token: string,
): Headers {
	// Defaults first, so model and caller headers override them.
	const headers = new Headers(defaultHeaders);
	for (const source of [modelHeaders, additionalHeaders]) {
		for (const [key, value] of Object.entries(source ?? {})) {
			if (value == null) headers.delete(key);
			else headers.set(key, value);
		}
	}

	headers.set("Authorization", `Bearer ${token}`);
	headers.set("chatgpt-account-id", accountId);
	return headers;
}

function buildSSEHeaders(
	defaultHeaders: Record<string, string>,
	modelHeaders: Record<string, string | null | undefined> | undefined,
	additionalHeaders: Record<string, string | null | undefined> | undefined,
	accountId: string,
	token: string,
	sessionId: string | undefined,
): Headers {
	const headers = buildBaseCodexHeaders(defaultHeaders, modelHeaders, additionalHeaders, accountId, token);
	headers.set("OpenAI-Beta", "responses=experimental");
	headers.set("accept", "text/event-stream");
	headers.set("content-type", "application/json");

	if (sessionId) {
		headers.set("session-id", sessionId);
		headers.set("x-client-request-id", sessionId);
	}

	return headers;
}

function buildWebSocketHeaders(
	defaultHeaders: Record<string, string>,
	modelHeaders: Record<string, string | null | undefined> | undefined,
	additionalHeaders: Record<string, string | null | undefined> | undefined,
	accountId: string,
	token: string,
	requestId: string,
): Headers {
	const headers = buildBaseCodexHeaders(defaultHeaders, modelHeaders, additionalHeaders, accountId, token);
	headers.delete("accept");
	headers.delete("content-type");
	headers.delete("OpenAI-Beta");
	headers.delete("openai-beta");
	headers.set("OpenAI-Beta", OPENAI_BETA_RESPONSES_WEBSOCKETS);
	headers.set("x-client-request-id", requestId);
	headers.set("session-id", requestId);
	return headers;
}

function getServiceTierCostMultiplier(serviceTier: ServiceTier): number {
	switch (serviceTier) {
		case "flex":
			return 0.5;
		case "priority":
			// Pi's model registry provides no priority rate; use the generic tier rate.
			return 2;
		default:
			return 1;
	}
}

function applyServiceTierPricing(usage: AssistantMessage["usage"], serviceTier: ServiceTier): void {
	const multiplier = getServiceTierCostMultiplier(serviceTier);
	if (multiplier === 1) return;
	usage.cost.input *= multiplier;
	usage.cost.output *= multiplier;
	usage.cost.cacheRead *= multiplier;
	usage.cost.cacheWrite *= multiplier;
	usage.cost.total = usage.cost.input + usage.cost.output + usage.cost.cacheRead + usage.cost.cacheWrite;
}

function resolveCodexServiceTier(responseServiceTier: ServiceTier, requestServiceTier: ServiceTier): ServiceTier {
	if (responseServiceTier === "default" && (requestServiceTier === "flex" || requestServiceTier === "priority")) {
		return requestServiceTier;
	}
	return responseServiceTier ?? requestServiceTier;
}

interface CodexCompat {
	supportsStrictMode?: boolean;
	supportsOpenAIGrammarTools?: boolean;
	supportsToolSearch?: boolean;
	supportsAdditionalTools?: boolean;
	supportsMidConvoSystemMessages?: boolean;
	supportsMidConvoEffort?: boolean;
	supportsMaxOutputTokens?: boolean;
}

function codexCompat<TApi extends Api>(model: Model<TApi>): CodexCompat {
	return (model.compat ?? {}) as CodexCompat;
}

/** Provider-native effort for a requested level; null when the model takes no reasoning field for it. */
function resolveReasoningEffort<TApi extends Api>(model: Model<TApi>, effort: string): string | null {
	const map = model.thinkingLevelMap as Record<string, string | null | undefined> | undefined;
	if (effort === "none") return map?.off === undefined ? "none" : map.off;
	return map?.[effort] ?? effort;
}

/**
 * The effort Pi's openai-codex `streamSimple` requests and, on a model that takes
 * mid-conversation effort, its resolved form for `prepareResponsesPrompt`: the request's
 * own effort when no earlier reply set one, else a configuration_update item when it
 * differs from the effort before it.
 */
function codexReasoning<TApi extends Api>(model: Model<TApi>, options: SimpleStreamOptions | undefined): { reasoningEffort?: string; configurationUpdateEffort?: string } {
	const clamped = options?.reasoning ? clampThinkingLevel(model, options.reasoning) : "off";
	// Off is sent as effort none, so with configuration_update items switching to it keeps the cache.
	const reasoningEffort = clamped !== "off" ? clamped : model.reasoning ? "none" : undefined;
	if (!codexCompat(model).supportsMidConvoEffort || reasoningEffort === undefined) return { reasoningEffort };
	return { reasoningEffort, configurationUpdateEffort: resolveReasoningEffort(model, reasoningEffort) ?? undefined };
}

type ClampMaxTokens = (model: unknown, context: unknown, maxTokens: number) => number;
let clampMaxTokensToContext: Promise<ClampMaxTokens | undefined> | undefined;

/**
 * The output cap Pi's `streamSimple` sends: the caller's or the model's, fitted into the
 * context window by the host's own clamp. A host without the subpath sends it unclamped.
 */
async function maxTokensForRequest<TApi extends Api>(model: Model<TApi>, context: Context, options: SimpleStreamOptions | undefined): Promise<number | undefined> {
	const requested = options?.maxTokens ?? model.maxTokens;
	if (!requested) return undefined;
	clampMaxTokensToContext ??= dynamicImport("@earendil-works/pi-ai/api/simple-options").then(
		(module) => (typeof module.clampMaxTokensToContext === "function" ? (module.clampMaxTokensToContext as ClampMaxTokens) : undefined),
		() => undefined,
	);
	const clamp = await clampMaxTokensToContext;
	return clamp ? clamp(model, context, requested) : requested;
}

export function buildRequestBody<TApi extends Api>(model: Model<TApi>, context: Context, options?: SimpleStreamOptions): ResponsesBody {
	const compat = codexCompat(model);
	const supportsStrictMode = compat.supportsStrictMode ?? true;
	const supportsOpenAIGrammarTools = compat.supportsOpenAIGrammarTools ?? false;
	const supportsToolSearch = compat.supportsToolSearch ?? false;
	const supportsAdditionalTools = compat.supportsAdditionalTools ?? false;
	const supportsMidConvoSystemMessages = compat.supportsMidConvoSystemMessages ?? false;
	const transcript = resolveRequestTranscript(context, supportsMidConvoSystemMessages);
	const grammarToolInputProperties = createGrammarToolInputProperties(declaredTools(transcript), supportsOpenAIGrammarTools);
	const { reasoningEffort, configurationUpdateEffort } = codexReasoning(model, options);
	const fieldToolPlacement = isTranscript(transcript) ? undefined : splitDeferredTools(transcript, supportsToolSearch);
	const requestTools = fieldToolPlacement?.immediate
		?? resolveTranscriptTools(transcript.messages, getResponsesToolSupport({ supportsMidConvoSystemMessages, supportsAdditionalTools, supportsToolSearch })).requestTools;
	// The system prompt leads the input as a developer item, never top-level `instructions`:
	// from GPT-6.2 on the backend appends `instructions` after the input, so every turn
	// changed the prompt ahead of the system prompt and it was never served from cache.
	const { input, requestEffortBaseline } = prepareResponsesPrompt(model, transcript, CODEX_TOOL_CALL_PROVIDERS, {
		grammarToolInputProperties,
		supportsMidConvoSystemMessages,
		supportsAdditionalTools,
		supportsToolSearch,
		deferredTools: fieldToolPlacement?.deferred,
		toolOptions: { strict: null, supportsStrictMode, supportsOpenAIGrammarTools },
		configurationUpdateEffort,
	});
	const cacheSessionId = options?.cacheRetention === "none" ? undefined : options?.sessionId;

	const body: ResponsesBody = {
		model: model.id,
		store: false,
		stream: true,
		input,
		text: { verbosity: ((options as { textVerbosity?: string } | undefined)?.textVerbosity ?? "low") as string },
		include: ["reasoning.encrypted_content"],
		prompt_cache_key: clampOpenAIPromptCacheKey(cacheSessionId),
		tool_choice: (options as { toolChoice?: "auto" | "none" | "required" } | undefined)?.toolChoice ?? "auto",
		parallel_tool_calls: true,
	};

	if (options?.maxTokens && (compat.supportsMaxOutputTokens ?? true)) {
		body.max_output_tokens = Math.max(options.maxTokens, MIN_OUTPUT_TOKENS);
	}

	if ((options as { temperature?: number } | undefined)?.temperature !== undefined) {
		body.temperature = (options as { temperature?: number }).temperature;
	}

	const serviceTier = (options as { serviceTier?: string } | undefined)?.serviceTier;
	if (serviceTier !== undefined) {
		body.service_tier = serviceTier;
	}

	if (requestTools.length > 0) {
		body.tools = convertResponsesTools(requestTools, { strict: null, supportsStrictMode, supportsOpenAIGrammarTools });
	}

	if (reasoningEffort !== undefined) {
		const effort = requestEffortBaseline ?? resolveReasoningEffort(model, reasoningEffort);
		if (effort !== null) {
			body.reasoning = {
				effort,
				summary: ((options as { reasoningSummary?: string } | undefined)?.reasoningSummary ?? "auto") as string,
			};
		}
	}

	return body;
}

const NON_RETRYABLE_PROVIDER_LIMIT_ERROR_PATTERN = /GoUsageLimitError|FreeUsageLimitError|Monthly usage limit reached|available balance|usage_limit_reached|usage_not_included|insufficient_quota|out of budget|quota exceeded|billing/i;
const RETRYABLE_PROVIDER_ERROR_PATTERN = /overloaded|rate.?limit|too many requests|429|500|502|503|504|524|service.?unavailable|server.?error|internal.?error|provider.?returned.?error|network.?error|connection.?error|connection.?refused|connection.?lost|other side closed|fetch failed|getaddrinfo|ENOTFOUND|EAI_AGAIN|upstream.?connect|reset before headers|socket hang up|socket connection was closed|timed? out|timeout|terminated|websocket.?closed|websocket.?error|ended without|stream ended before message_stop|stream ended before a terminal response event|http2 request did not get a response|retry delay|you can retry your request|try your request again|please retry your request|ResourceExhausted/i;

export function isRetryableError(status: number, errorText: string): boolean {
	if (NON_RETRYABLE_PROVIDER_LIMIT_ERROR_PATTERN.test(errorText)) return false;
	if (status === 429 || status === 500 || status === 502 || status === 503 || status === 504 || status === 524) return true;
	return RETRYABLE_PROVIDER_ERROR_PATTERN.test(errorText);
}

export function withHttpStatusPrefix(status: number, message: string): string {
	const trimmed = message.trim() || "Request failed";
	if (HTTP_STATUS_MESSAGE_PREFIX.test(trimmed)) return trimmed;
	return `HTTP ${status}: ${trimmed}`;
}

function sleep(ms: number, signal: AbortSignal | undefined): Promise<void> {
	return new Promise((resolve, reject) => {
		if (signal?.aborted) {
			reject(new Error("Request was aborted"));
			return;
		}

		const onAbort = () => {
			clearTimeout(timeout);
			reject(new Error("Request was aborted"));
		};
		// A finished backoff removes its listener, so repeated retries do not pile them up on the signal.
		const timeout = setTimeout(() => {
			signal?.removeEventListener("abort", onAbort);
			resolve();
		}, ms);
		signal?.addEventListener("abort", onAbort, { once: true });
	});
}

export function responseHeaderTimeoutMsFromOptions(options: SimpleStreamOptions | undefined): number {
	const value = (options as { timeoutMs?: unknown } | undefined)?.timeoutMs;
	return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : SSE_RESPONSE_HEADER_TIMEOUT_MS;
}

function transportTimeoutMs(value: unknown, fallback: number): number {
	if (value === undefined) return fallback;
	if (typeof value !== "number" || !Number.isFinite(value) || value < 0) throw new Error(`Invalid transport timeout: ${String(value)}`);
	return value;
}

function httpIdleTimeoutMsFromOptions(options: SimpleStreamOptions | undefined): number {
	// Pi passes its httpIdleTimeoutMs setting through the provider's timeoutMs.
	return transportTimeoutMs((options as { httpIdleTimeoutMs?: number } | undefined)?.httpIdleTimeoutMs ?? options?.timeoutMs, HTTP_IDLE_TIMEOUT_MS);
}

/** Owns cancellation from the request through EOF or cancellation of its body. */
export async function fetchWithResponseHeaderTimeout(
	url: string,
	init: RequestInit,
	parentSignal: AbortSignal | undefined,
	timeoutMs = SSE_RESPONSE_HEADER_TIMEOUT_MS,
	idleTimeoutMs = HTTP_IDLE_TIMEOUT_MS,
): Promise<Response> {
	if (parentSignal?.aborted) throw new Error("Request was aborted");

	const controller = new AbortController();
	let timedOut = false;
	let parentAborted = false;
	let stopBody: ((error: Error) => void) | undefined;
	const timeoutError = Object.assign(new Error(`response_header_timeout_ms=${timeoutMs}\nCodex Responses SSE response headers timed out after ${timeoutMs}ms`), { code: "RESPONSE_HEADER_TIMEOUT", timeoutMs });

	const onParentAbort = () => {
		parentAborted = true;
		controller.abort(parentSignal?.reason);
		stopBody?.(new Error("Request was aborted"));
	};

	parentSignal?.addEventListener("abort", onParentAbort, { once: true });
	const timeout = setTimeout(() => {
		timedOut = true;
		controller.abort(timeoutError);
	}, Math.max(1, timeoutMs));
	const cleanup = () => {
		clearTimeout(timeout);
		parentSignal?.removeEventListener("abort", onParentAbort);
	};

	try {
		const response = await fetch(url, { ...init, signal: controller.signal });
		clearTimeout(timeout);
		if (!response.body) {
			cleanup();
			return response;
		}
		const reader = response.body.getReader();
		let finished = false;
		let idleTimer: ReturnType<typeof setTimeout> | undefined;
		const finish = () => {
			finished = true;
			clearTimeout(idleTimer);
			cleanup();
		};
		const body = new ReadableStream<Uint8Array>({
			start(streamController) {
				stopBody = (error) => {
					if (finished) return;
					finish();
					streamController.error(error);
					controller.abort(error);
					// Fetch abort can already have errored the upstream reader.
					void reader.cancel(error).catch(() => {});
				};
				if (parentSignal?.aborted) stopBody(new Error("Request was aborted"));
			},
			async pull(streamController) {
				if (finished) return;
				if (idleTimeoutMs > 0) idleTimer = setTimeout(() => stopBody?.(new Error(`http_idle_timeout_ms=${idleTimeoutMs}\nCodex SSE body idle timeout`)), idleTimeoutMs);
				try {
					const { done, value } = await reader.read();
					clearTimeout(idleTimer);
					if (finished) return;
					if (done) {
						finish();
						reader.releaseLock();
						streamController.close();
					} else streamController.enqueue(value);
				} catch (error) {
					if (finished) return;
					finish();
					streamController.error(error);
				}
			},
			async cancel(reason) {
				finish();
				controller.abort(reason);
				await reader.cancel(reason).catch(() => {});
			},
		});
		return new Response(body, { status: response.status, statusText: response.statusText, headers: response.headers });
	} catch (error) {
		cleanup();
		if (timedOut) throw timeoutError;
		if (parentAborted || parentSignal?.aborted) throw new Error("Request was aborted");
		throw error;
	}
}

/**
 * Server-sent event data from a UTF-8 byte stream, read as pi-ai's `utils/sse` `SseDecoder`
 * reads it: lines end with LF, CRLF or CR, and a blank line ends an event. Only new text
 * is scanned and an incomplete line is read once when it ends, so a large event that
 * arrives in many chunks, such as a streamed image result, costs time linear in its size.
 * pi-ai below 1.6.1 has no such decoder, so the shim keeps its own.
 */
class SseDataDecoder {
	private readonly decoder = new TextDecoder();
	/** The incomplete last line. */
	private pendingLine = "";
	/** The last text ended with CR, so a leading LF of the next text completes that CRLF. */
	private skipLeadingLf = false;
	private data: string[] = [];

	/** The data of each event these bytes complete. */
	push(bytes: Uint8Array): string[] {
		return this.decodeText(this.decoder.decode(bytes, { stream: true }));
	}

	/** The data of the remaining events, with a last one the stream ended without a blank line. */
	end(): string[] {
		const events = this.decodeText(this.decoder.decode());
		if (this.pendingLine) this.decodeLine(this.pendingLine, events);
		this.pendingLine = "";
		this.skipLeadingLf = false;
		this.decodeLine("", events);
		return events;
	}

	private decodeText(text: string): string[] {
		const events: string[] = [];
		let start = this.skipLeadingLf && text.startsWith("\n") ? 1 : 0;
		if (text.length > 0) this.skipLeadingLf = false;
		for (let index = start; index < text.length; index++) {
			const char = text[index];
			if (char !== "\r" && char !== "\n") continue;
			this.decodeLine(this.pendingLine + text.slice(start, index), events);
			this.pendingLine = "";
			if (char === "\r") {
				if (index + 1 === text.length) this.skipLeadingLf = true;
				else if (text[index + 1] === "\n") index++;
			}
			start = index + 1;
		}
		this.pendingLine += text.slice(start);
		return events;
	}

	private decodeLine(line: string, events: string[]): void {
		if (line === "") {
			if (this.data.length > 0) events.push(this.data.join("\n"));
			this.data = [];
			return;
		}
		const colon = line.indexOf(":");
		if ((colon === -1 ? line : line.slice(0, colon)) !== "data") return;
		const value = colon === -1 ? "" : line.slice(colon + 1);
		this.data.push(value.startsWith(" ") ? value.slice(1) : value);
	}
}

/** The trimmed data of each event in an SSE response body, leaving out empty data and `[DONE]`. */
export async function* readSseData(response: Response): AsyncIterable<string> {
	if (!response.body) return;

	const reader = response.body.getReader();
	const sse = new SseDataDecoder();

	try {
		while (true) {
			const { done, value } = await reader.read();
			// EOF ends the residual event: the backend may close right after the
			// terminal event without the blank line that normally closes it.
			for (const data of done ? sse.end() : sse.push(value)) {
				const trimmed = data.trim();
				if (trimmed && trimmed !== "[DONE]") yield trimmed;
			}
			if (done) break;
		}
	} finally {
		try {
			await reader.cancel();
		} catch {
			// ignore cancellation errors
		}
		try {
			reader.releaseLock();
		} catch {
			// ignore lock release errors
		}
	}
}

async function* parseSSE(response: Response): AsyncIterable<StreamEventShape> {
	for await (const data of readSseData(response)) {
		let event: StreamEventShape;
		try {
			event = JSON.parse(data) as StreamEventShape;
		} catch {
			// Ignore malformed SSE chunks and continue consuming the stream.
			continue;
		}
		yield event;
	}
}

function getWebSocketConstructor(): WebSocketConstructorLike | null {
	const ctor = (globalThis as typeof globalThis & { WebSocket?: WebSocketConstructorLike }).WebSocket;
	return typeof ctor === "function" ? ctor : null;
}

function envFirst(names: string[]): string | undefined {
	if (typeof process === "undefined") return undefined;
	for (const name of names) {
		const value = process.env[name];
		if (value?.trim()) return value.trim();
	}
	return undefined;
}

function noProxyMatches(hostname: string, noProxy: string | undefined): boolean {
	if (!noProxy) return false;
	const host = hostname.toLowerCase();
	for (const rawPart of noProxy.split(",")) {
		const part = rawPart.trim().toLowerCase();
		if (!part) continue;
		if (part === "*") return true;
		const normalized = part.startsWith(".") ? part.slice(1) : part;
		if (host === normalized || host.endsWith(`.${normalized}`)) return true;
	}
	return false;
}

export function proxyForWebSocketUrl(rawUrl: string): string | undefined {
	let url: URL;
	try {
		url = new URL(rawUrl);
	} catch {
		return undefined;
	}
	const noProxy = envFirst(["NO_PROXY", "no_proxy"]);
	if (noProxyMatches(url.hostname, noProxy)) return undefined;
	if (url.protocol === "wss:" || url.protocol === "https:") return envFirst(["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]);
	if (url.protocol === "ws:" || url.protocol === "http:") return envFirst(["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"]);
	return undefined;
}

async function proxyDispatcherForUrl(rawUrl: string): Promise<Dispatcher | undefined> {
	const proxy = proxyForWebSocketUrl(rawUrl);
	if (!proxy) return undefined;
	const { ProxyAgent } = await import("undici");
	return new ProxyAgent(proxy);
}

export async function webSocketOptionsForUrl(url: string, headers: Record<string, string>): Promise<{ headers: Record<string, string>; dispatcher?: Dispatcher }> {
	const dispatcher = await proxyDispatcherForUrl(url);
	return dispatcher ? { headers, dispatcher } : { headers };
}

function getWebSocketReadyState(socket: WebSocketLike): number | undefined {
	return typeof socket.readyState === "number" ? socket.readyState : undefined;
}

function isWebSocketReusable(socket: WebSocketLike): boolean {
	const readyState = getWebSocketReadyState(socket);
	return readyState === undefined || readyState === 1;
}

function closeWebSocket(socket: WebSocketLike, code = 1000, reason = "done"): void {
	// Before OPEN, close() aborts the HTTP upgrade. An open socket starts
	// the WebSocket closing handshake instead.
	socket.close(code, reason);
}


function scheduleSessionWebSocketExpiry(cacheKey: string, entry: SessionWebSocketCacheEntry): void {
	if (entry.idleTimer) {
		clearTimeout(entry.idleTimer);
	}
	entry.idleTimer = setTimeout(() => {
		if (entry.busy) return;
		websocketSessionCache.delete(cacheKey);
		try {
			closeWebSocket(entry.socket, 1000, "idle_timeout");
		} catch (error) {
			console.error("Codex WebSocket idle cleanup failed:", error);
		}
	}, SESSION_WEBSOCKET_CACHE_TTL_MS);
}

function extractWebSocketError(event: unknown): Error {
	if (event && typeof event === "object" && "message" in event) {
		const message = (event as { message?: unknown }).message;
		if (typeof message === "string" && message.length > 0) {
			return new Error(message);
		}
	}
	return new Error("WebSocket error");
}

function extractWebSocketCloseError(event: unknown): Error {
	if (event && typeof event === "object") {
		const code = "code" in event ? (event as { code?: unknown }).code : undefined;
		const reason = "reason" in event ? (event as { reason?: unknown }).reason : undefined;
		const codeText = typeof code === "number" ? ` ${code}` : "";
		const reasonText = typeof reason === "string" && reason.length > 0 ? ` ${reason}` : "";
		return new Error(`WebSocket closed${codeText}${reasonText}`.trim());
	}
	return new Error("WebSocket closed");
}

async function connectWebSocket(url: string, headers: Headers, signal: AbortSignal | undefined, timeoutMs: number): Promise<WebSocketLike> {
	const WebSocketCtor = getWebSocketConstructor();
	if (!WebSocketCtor) {
		throw new Error("WebSocket transport is not available in this runtime");
	}

	const wsHeaders = headersToRecord(headers);
	delete wsHeaders["OpenAI-Beta"];
	const options = await webSocketOptionsForUrl(url, wsHeaders);
	if (signal?.aborted) throw new Error("Request was aborted");
	const socket = new WebSocketCtor(url, options);

	return new Promise((resolve, reject) => {
		let settled = false;
		let timeout: ReturnType<typeof setTimeout> | undefined;

		const onOpen = () => {
			if (settled) return;
			settled = true;
			cleanup();
			resolve(socket);
		};
		const fail = (error: Error, reason: string) => {
			if (settled) return;
			settled = true;
			cleanup();
			try {
				closeWebSocket(socket, 1000, reason);
				reject(error);
			} catch (closeError) {
				reject(closeError);
			}
		};
		const onError = (event: unknown) => fail(extractWebSocketError(event), "connect_error");
		const onClose = (event: unknown) => fail(extractWebSocketCloseError(event), "connect_closed");
		const onAbort = () => fail(new Error("Request was aborted"), "aborted");

		const cleanup = () => {
			clearTimeout(timeout);
			socket.removeEventListener("open", onOpen);
			socket.removeEventListener("error", onError);
			socket.removeEventListener("close", onClose);
			signal?.removeEventListener("abort", onAbort);
		};

		socket.addEventListener("open", onOpen);
		socket.addEventListener("error", onError);
		socket.addEventListener("close", onClose);
		signal?.addEventListener("abort", onAbort);
		if (signal?.aborted) { onAbort(); return; }
		if (timeoutMs > 0) timeout = setTimeout(() => {
			fail(new Error(`websocket_connect_timeout_ms=${timeoutMs}\nCodex WebSocket connect timeout`), "connect_timeout");
		}, timeoutMs);
	});
}

async function acquireWebSocket(
	url: string,
	headers: Headers,
	sessionId: string | undefined,
	signal: AbortSignal | undefined,
	connectTimeoutMs: number,
): Promise<AcquiredWebSocket> {
	if (!sessionId) {
		const socket = await connectWebSocket(url, headers, signal, connectTimeoutMs);
		return {
			socket,
			reused: false,
			release: () => closeWebSocket(socket),
		};
	}

	const cached = websocketSessionCache.get(sessionId);
	if (cached) {
		if (cached.idleTimer) {
			clearTimeout(cached.idleTimer);
			cached.idleTimer = undefined;
		}

		if (!cached.busy && Date.now() - cached.createdAt >= SESSION_WEBSOCKET_MAX_AGE_MS) {
			websocketSessionCache.delete(sessionId);
			closeWebSocket(cached.socket, 1000, "connection_age_limit");
		} else if (!cached.busy && isWebSocketReusable(cached.socket)) {
			cached.busy = true;
			return {
				socket: cached.socket,
				entry: cached,
				reused: true,
				release: ({ keep } = {}) => {
					if (!keep || !isWebSocketReusable(cached.socket)) {
						websocketSessionCache.delete(sessionId);
						closeWebSocket(cached.socket);
						return;
					}
					cached.busy = false;
					scheduleSessionWebSocketExpiry(sessionId, cached);
				},
			};
		}

		if (cached.busy) {
			const socket = await connectWebSocket(url, headers, signal, connectTimeoutMs);
			return {
				socket,
				reused: false,
				release: () => closeWebSocket(socket),
			};
		}

		if (websocketSessionCache.get(sessionId) === cached && !isWebSocketReusable(cached.socket)) {
			websocketSessionCache.delete(sessionId);
			closeWebSocket(cached.socket);
		}
	}

	const socket = await connectWebSocket(url, headers, signal, connectTimeoutMs);
	const entry: SessionWebSocketCacheEntry = { socket, busy: true, createdAt: Date.now() };
	websocketSessionCache.set(sessionId, entry);
	return {
		socket: entry.socket,
		entry,
		reused: false,
		release: ({ keep } = {}) => {
			if (!keep || !isWebSocketReusable(entry.socket)) {
				if (entry.idleTimer) clearTimeout(entry.idleTimer);
				if (websocketSessionCache.get(sessionId) === entry) {
					websocketSessionCache.delete(sessionId);
				}
				closeWebSocket(entry.socket);
				return;
			}
			entry.busy = false;
			scheduleSessionWebSocketExpiry(sessionId, entry);
		},
	};
}

async function decodeWebSocketData(data: unknown): Promise<string | null> {
	if (typeof data === "string") return data;
	if (data instanceof ArrayBuffer) {
		return new TextDecoder().decode(new Uint8Array(data));
	}
	if (ArrayBuffer.isView(data)) {
		return new TextDecoder().decode(new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
	}
	if (data && typeof data === "object" && "arrayBuffer" in data) {
		const arrayBuffer = await (data as { arrayBuffer: () => Promise<ArrayBuffer> }).arrayBuffer();
		return new TextDecoder().decode(new Uint8Array(arrayBuffer));
	}
	return null;
}

function requestBodyWithoutInput(body: ResponsesBody): ResponsesBody {
	const { input: _input, previous_response_id: _previousResponseId, ...rest } = body;
	return rest as ResponsesBody;
}

// Structural comparison walks both values without serializing the transcript.
function requestBodiesMatchExceptInput(a: ResponsesBody, b: ResponsesBody): boolean {
	return isDeepStrictEqual(requestBodyWithoutInput(a), requestBodyWithoutInput(b));
}

function getCachedWebSocketInputDelta(body: ResponsesBody, continuation: CachedWebSocketContinuationState): unknown[] | undefined {
	if (!requestBodiesMatchExceptInput(body, continuation.lastRequestBody)) {
		return undefined;
	}

	const currentInput = body.input ?? [];
	const baseline = [...(continuation.lastRequestBody.input ?? []), ...continuation.lastResponseItems];
	if (currentInput.length < baseline.length) {
		return undefined;
	}

	const prefix = currentInput.slice(0, baseline.length);
	if (!isDeepStrictEqual(prefix, baseline)) {
		return undefined;
	}

	return currentInput.slice(baseline.length);
}

function buildCachedWebSocketRequestBody(entry: SessionWebSocketCacheEntry, body: ResponsesBody): ResponsesBody {
	const continuation = entry.continuation;
	if (!continuation) {
		return body;
	}

	const delta = getCachedWebSocketInputDelta(body, continuation);
	if (!delta || !continuation.lastResponseId) {
		entry.continuation = undefined;
		return body;
	}

	return {
		...body,
		previous_response_id: continuation.lastResponseId,
		input: delta,
	};
}

/** Characters of received WebSocket events not yet taken by the stream
 *  consumer, counted from the moment each event arrives, before it is decoded.
 *  A WebSocket cannot be paused, so past this the response fails instead of
 *  buffering without limit. A binary frame counts its bytes. */
export const WEBSOCKET_QUEUE_MAX_CHARS = 32 * 1024 * 1024;

/** Size of a raw WebSocket payload as it arrives: characters of a text frame,
 *  bytes of a binary one. A payload of no known type counts as 0 and is
 *  dropped by `decodeWebSocketData`. */
function webSocketPayloadSize(data: unknown): number {
	if (typeof data === "string") return data.length;
	if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) return data.byteLength;
	if (data && typeof data === "object" && "size" in data && typeof (data as { size: unknown }).size === "number") return (data as { size: number }).size;
	return 0;
}

async function* parseWebSocket(socket: WebSocketLike, signal: AbortSignal | undefined, idleTimeoutMs: number): AsyncIterable<StreamEventShape> {
	const queue: StreamEventShape[] = [];
	/** Arrival size of each queued event, in queue order. */
	const queuedChars: number[] = [];
	/** Arrival size of every event received and not yet taken by the reader,
	 *  whether it still waits to be decoded or sits in `queue`. */
	let queuedTotal = 0;
	let overflowed = false;
	let pending: (() => void) | null = null;
	let done = false;
	let failed: Error | null = null;
	let closeError: Error | null = null;
	let sawCompletion = false;
	let pendingMessages = 0;
	let messageChain = Promise.resolve();
	let idleTimer: ReturnType<typeof setTimeout> | undefined;

	const wake = () => {
		if (!pending) return;
		const resolve = pending;
		pending = null;
		resolve();
	};

	// The bound is applied here, as each event arrives: the decode chain below
	// holds every raw payload until its turn, so a count taken there would miss
	// a burst that arrives before any decode runs.
	const onMessage = (event: unknown) => {
		if (overflowed) return;
		const data = event && typeof event === "object" && "data" in event ? (event as { data?: unknown }).data : undefined;
		const size = webSocketPayloadSize(data);
		if (queuedTotal + size > WEBSOCKET_QUEUE_MAX_CHARS) {
			overflowed = true;
			failed = new Error(`codex-websocket-queue-overflow=${queuedTotal + size}\nThe response arrived faster than it was consumed, past the ${WEBSOCKET_QUEUE_MAX_CHARS}-character WebSocket queue bound; the response was stopped.`);
			done = true;
			wake();
			return;
		}
		queuedTotal += size;
		pendingMessages++;
		messageChain = messageChain
			.then(async () => {
				let queued = false;
				try {
					if (overflowed) return;
					const text = await decodeWebSocketData(data);
					if (!text) return;
					let parsed: StreamEventShape;
					try {
						parsed = JSON.parse(text) as StreamEventShape;
					} catch {
						// ignore malformed websocket messages
						return;
					}
					const type = typeof parsed.type === "string" ? parsed.type : "";
					if (type === "response.completed" || type === "response.done" || type === "response.incomplete") {
						sawCompletion = true;
						closeError = null;
						done = true;
					}
					queue.push(parsed);
					queuedChars.push(size);
					queued = true;
				} finally {
					if (!queued) queuedTotal -= size;
				}
			})
			.catch((error: unknown) => {
				failed = error instanceof Error ? error : new Error(String(error));
				done = true;
			})
			.finally(() => {
				pendingMessages--;
				wake();
			});
	};

	const onError = (event: unknown) => {
		failed = extractWebSocketError(event);
		done = true;
		wake();
	};

	const onClose = (event: unknown) => {
		if (sawCompletion) {
			done = true;
			wake();
			return;
		}
		if (!closeError) {
			closeError = extractWebSocketCloseError(event);
		}
		done = true;
		wake();
	};

	const onAbort = () => {
		failed = new Error("Request was aborted");
		done = true;
		wake();
	};

	socket.addEventListener("message", onMessage);
	socket.addEventListener("error", onError);
	socket.addEventListener("close", onClose);
	signal?.addEventListener("abort", onAbort);

	try {
		while (true) {
			if (signal?.aborted) {
				throw new Error("Request was aborted");
			}
			// The queued events are dropped with the response they belong to.
			if (overflowed || failed) break;
			if (queue.length > 0) {
				queuedTotal -= queuedChars.shift() ?? 0;
				yield queue.shift() as StreamEventShape;
				continue;
			}
			if (done && pendingMessages === 0) break;
			await new Promise<void>((resolve) => {
				pending = resolve;
				if (idleTimeoutMs > 0) idleTimer = setTimeout(() => {
					failed = new Error(`http_idle_timeout_ms=${idleTimeoutMs}\nCodex WebSocket receive idle timeout`);
					done = true;
					wake();
				}, idleTimeoutMs);
			});
			clearTimeout(idleTimer);
		}

		if (failed) throw failed;
		if (closeError && !sawCompletion) throw closeError;
		if (!sawCompletion) {
			throw new Error("WebSocket stream closed before response.completed");
		}
	} finally {
		clearTimeout(idleTimer);
		socket.removeEventListener("message", onMessage);
		socket.removeEventListener("error", onError);
		socket.removeEventListener("close", onClose);
		signal?.removeEventListener("abort", onAbort);
	}
}

async function* countWebSocketEvents(
	events: AsyncIterable<StreamEventShape>,
	onEvent: () => void,
): AsyncIterable<StreamEventShape> {
	for await (const event of events) {
		onEvent();
		yield event;
	}
}

function isRetryableEarlyWebSocketError(error: unknown): boolean {
	const message = error instanceof Error ? error.message : String(error);
	return /^WebSocket (error|closed)(?:\s|$)/.test(message);
}

function isWebSocketConnectionLimitReachedError(error: unknown): boolean {
	const candidate = error as { code?: unknown; message?: unknown };
	if (candidate?.code === WEBSOCKET_CONNECTION_LIMIT_REACHED_CODE) return true;
	return typeof candidate?.message === "string" && candidate.message.includes(WEBSOCKET_CONNECTION_LIMIT_REACHED_CODE);
}

export function isPreviousResponseNotFoundError(error: unknown): boolean {
	const candidate = error as { code?: unknown; message?: unknown };
	if (candidate?.code === PREVIOUS_RESPONSE_NOT_FOUND_CODE) return true;
	return typeof candidate?.message === "string" && candidate.message.includes(PREVIOUS_RESPONSE_NOT_FOUND_CODE);
}

async function* mapCodexEvents(events: AsyncIterable<StreamEventShape>): AsyncIterable<StreamEventShape> {
	let sawTerminalResponse = false;
	const completedOutputItems = new Set<string>();
	const outputItemKey = (item: unknown, index?: number): string | undefined => {
		if (!item || typeof item !== "object") return undefined;
		const candidate = item as { id?: unknown; type?: unknown };
		if (typeof candidate.id === "string" && typeof candidate.type === "string") return `${candidate.type}:${candidate.id}`;
		return typeof candidate.type === "string" && typeof index === "number" ? `${candidate.type}:index:${index}` : undefined;
	};
	for await (const event of events) {
		const type = typeof event.type === "string" ? event.type : undefined;
		if (!type) continue;

		if (type === "error") {
			const error = new Error(`Codex error: ${event.message || event.code || JSON.stringify(event)}`) as Error & { code?: string };
			if (typeof event.code === "string") error.code = event.code;
			throw error;
		}

		if (type === "response.failed") {
			const responseError = event.response?.error as { code?: unknown; message?: unknown } | undefined;
			const error = new Error(typeof responseError?.message === "string" ? responseError.message : "Codex response failed") as Error & { code?: string };
			if (typeof responseError?.code === "string") error.code = responseError.code;
			throw error;
		}

		if (type === "response.done" || type === "response.completed" || type === "response.incomplete") {
			sawTerminalResponse = true;
			const response = event.response;
			const output = Array.isArray(response?.output) ? response.output : [];
			for (let outputIndex = 0; outputIndex < output.length; outputIndex++) {
				const item = output[outputIndex];
				if (!item || typeof item !== "object") continue;
				const itemType = (item as { type?: unknown }).type;
				if (itemType !== "image_generation_call" && itemType !== "web_search_call") continue;
				const key = outputItemKey(item, outputIndex);
				if (key && completedOutputItems.has(key)) continue;
				if (key) completedOutputItems.add(key);
				yield { type: "response.output_item.done", output_index: outputIndex, item } as StreamEventShape;
			}
			yield {
				...event,
				type: "response.completed",
				response: response ? { ...response, status: normalizeCodexStatus(response.status) } : response,
			};
			return;
		}

		if (type === "response.output_item.done") {
			const key = outputItemKey(event.item, typeof event.output_index === "number" ? event.output_index : undefined);
			if (key) completedOutputItems.add(key);
		}

		yield event;
	}

	if (!sawTerminalResponse) {
		throw new Error("Stream closed before response.completed");
	}
}

function normalizeCodexStatus(status: string | undefined): string | undefined {
	if (typeof status !== "string") return undefined;
	return CODEX_RESPONSE_STATUSES.has(status) ? status : undefined;
}

function getLatestUserText(context: Context): string | undefined {
	for (let i = context.messages.length - 1; i >= 0; i--) {
		const message = context.messages[i];
		if (message.role !== "user") continue;
		if (typeof message.content === "string") {
			const trimmed = message.content.trim();
			if (trimmed) return trimmed;
			continue;
		}
		const text = message.content
			.filter((item) => item.type === "text")
			.map((item) => item.text)
			.join("\n")
			.trim();
		if (text) return text;
	}
	return undefined;
}

async function* captureGeneratedImages(
	events: AsyncIterable<StreamEventShape>,
	options: {
		cwd: string;
		requestPrompt?: string;
		onImageSaved: (image: SavedGeneratedImage, imageData: { data: string; mimeType: string }) => void;
		onWebSearchCaptured?: (search: SurfacedWebSearch) => void;
	},
): AsyncIterable<StreamEventShape> {
	let responseId: string | undefined;

	for await (const event of events) {
		if (event.type === "response.created" && event.response?.id) {
			responseId = event.response.id;
		}

		if (event.type === "response.output_item.done" && event.item?.type === "image_generation_call") {
			const callId = typeof event.item.id === "string" ? event.item.id : undefined;
			const result = typeof event.item.result === "string" ? event.item.result : undefined;
			if (callId && result) {
				try {
					const outputFormat = typeof event.item.output_format === "string" ? event.item.output_format : undefined;
					const normalizedOutputFormat = normalizeImageOutputFormat(outputFormat);
					const settings = loadSettings(options.cwd);
					const imageModel = typeof event.item.model === "string" ? event.item.model : settings.imageModel;
					const saved = await saveOpenAICodexGeneratedImage(options.cwd, {
						responseId,
						callId,
						result,
						outputFormat: normalizedOutputFormat,
						imageModel,
						revisedPrompt:
							typeof event.item.revised_prompt === "string" ? event.item.revised_prompt : options.requestPrompt,
					});
					options.onImageSaved(saved, {
						data: result,
						mimeType: `image/${normalizedOutputFormat}`,
					});
				} catch {
					// Image persistence is best-effort. Do not write raw diagnostics to
					// stdout/stderr from inside the TUI; terminal output can corrupt active
					// widgets and boxes.
				}
			}
		}

		if (event.type === "response.output_item.done" && event.item?.type === "web_search_call") {
			const search = extractWebSearch(event.item);
			if (search) {
				options.onWebSearchCaptured?.(search);
			}
		}

		yield event;
	}
}

async function processCapturedResponsesStream<TApi extends Api>(
	events: AsyncIterable<StreamEventShape>,
	output: AssistantMessage,
	stream: AssistantMessageEventStream,
	model: Model<TApi>,
	options: SimpleStreamOptions | undefined,
	grammarToolInputProperties: ReadonlyMap<string, string>,
	deps: {
		onImageSaved?: (savedImage: SavedGeneratedImage, imageData: { data: string; mimeType: string }) => void;
		onWebSearchCaptured?: (search: SurfacedWebSearch) => void;
	},
	cwd: string,
	requestPrompt: string | undefined,
): Promise<void> {
	const tappedEvents = captureGeneratedImages(mapCodexEvents(events), {
		cwd,
		requestPrompt,
		onImageSaved: (image, imageData) => deps.onImageSaved?.(image, imageData),
		onWebSearchCaptured: (search) => deps.onWebSearchCaptured?.(search),
	});

	await processResponsesStream(tappedEvents as AsyncIterable<never>, output, stream, model, {
		serviceTier: (options as { serviceTier?: ServiceTier } | undefined)?.serviceTier,
		grammarToolInputProperties,
		resolveServiceTier: resolveCodexServiceTier,
		applyServiceTierPricing,
	});
}

async function processWebSocketStream<TApi extends Api>(
	url: string,
	body: ResponsesBody,
	headers: Headers,
	output: AssistantMessage,
	stream: AssistantMessageEventStream,
	model: Model<TApi>,
	onStart: () => void,
	options: SimpleStreamOptions | undefined,
	grammarToolInputProperties: ReadonlyMap<string, string>,
	cacheSessionId: string | undefined,
	deps: {
		onImageSaved?: (savedImage: SavedGeneratedImage, imageData: { data: string; mimeType: string }) => void;
		onWebSearchCaptured?: (search: SurfacedWebSearch) => void;
	},
	cwd: string,
	requestPrompt: string | undefined,
): Promise<void> {
	let streamStarted = false;

	for (let attempt = 0; attempt < 2; attempt++) {
		const { socket, entry, release, reused } = await acquireWebSocket(url, headers, cacheSessionId, options?.signal, transportTimeoutMs(options?.websocketConnectTimeoutMs, WEBSOCKET_CONNECT_TIMEOUT_MS));
		let keepConnection = true;
		let released = false;
		let eventCount = 0;
		const transport = (options as { transport?: string } | undefined)?.transport ?? "auto";
		const useCachedContext = transport === "websocket-cached" || transport === "auto";
		// ChatGPT Codex Responses rejects `store: true` ("Store must be set to false").
		// WebSocket continuation still works via connection-scoped previous_response_id state.
		const fullBody = body;
		const requestBody = useCachedContext && entry ? buildCachedWebSocketRequestBody(entry, fullBody) : fullBody;

		const releaseOnce = (releaseOptions?: { keep?: boolean }) => {
			if (released) return;
			released = true;
			release(releaseOptions);
		};

		try {
			socket.send(JSON.stringify({ type: "response.create", ...requestBody }));
			if (!streamStarted) {
				onStart();
				stream.push({ type: "start", partial: output });
				streamStarted = true;
			}
			await processCapturedResponsesStream(
				countWebSocketEvents(parseWebSocket(socket, options?.signal, httpIdleTimeoutMsFromOptions(options)), () => {
					eventCount++;
				}),
				output,
				stream,
				model,
				options,
				grammarToolInputProperties,
				deps,
				cwd,
				requestPrompt,
			);
			if (options?.signal?.aborted) {
				keepConnection = false;
			} else if (useCachedContext && entry && output.responseId) {
				const responseItems = convertResponsesMessages(model, { messages: [output] }, CODEX_TOOL_CALL_PROVIDERS, {
					grammarToolInputProperties,
				}).filter((item) => {
					const type = typeof item === "object" && item !== null ? (item as { type?: unknown }).type : undefined;
					return type !== "function_call_output" && type !== "custom_tool_call_output";
				});
				entry.continuation = {
					lastRequestBody: fullBody,
					lastResponseId: output.responseId,
					lastResponseItems: responseItems,
				};
			}
			releaseOnce({ keep: keepConnection });
			return;
		} catch (error) {
			if (entry) {
				entry.continuation = undefined;
			}
			keepConnection = false;
			releaseOnce({ keep: false });
			// A cached continuation can disappear server-side. Clear local state above,
			// reconnect, and retry once with the full request body.
			if (attempt === 0 && !options?.signal?.aborted && isPreviousResponseNotFoundError(error)) {
				continue;
			}
			// Pi's stock provider reuses session WebSockets. In practice the Codex
			// backend sometimes cleanly closes an idle cached socket between turns;
			// if that stale socket fails before any response event, retry once on a
			// fresh WebSocket without changing request shape or falling back transports.
			if (attempt === 0 && reused && eventCount === 0 && !options?.signal?.aborted && isRetryableEarlyWebSocketError(error)) {
				continue;
			}
			throw error;
		} finally {
			releaseOnce({ keep: keepConnection });
		}
	}
}

function extractWebSearch(item: StreamEventShape["item"]): SurfacedWebSearch | undefined {
	if (!item || item.type !== "web_search_call") return undefined;
	const callId = typeof item.id === "string" ? item.id : undefined;
	if (!callId) return undefined;

	const action = typeof item.action === "object" && item.action !== null ? (item.action as Record<string, unknown>) : undefined;
	const query = typeof action?.query === "string" ? action.query : undefined;
	const queries = Array.isArray(action?.queries) ? action.queries.filter((value): value is string => typeof value === "string") : [];
	const sourceUrls = Array.isArray(action?.sources)
		? action.sources
				.map((source) => (typeof source === "object" && source !== null ? (source as Record<string, unknown>) : undefined))
				.map((source) => (typeof source?.url === "string" ? source.url : undefined))
				.filter((url): url is string => typeof url === "string")
		: [];

	const results = Array.isArray(item.results)
		? item.results
				.map((result) => (typeof result === "object" && result !== null ? (result as Record<string, unknown>) : undefined))
				.filter((result): result is Record<string, unknown> => !!result)
		: [];

	const titledSources: Array<{ title?: string; url: string }> = [];
	for (const result of results) {
		if (typeof result.url !== "string") continue;
		titledSources.push({
			title: typeof result.title === "string" ? result.title : undefined,
			url: result.url,
		});
	}

	const seenUrls = new Set<string>();
	const sources: Array<{ title?: string; url: string }> = [];
	for (const source of titledSources) {
		if (seenUrls.has(source.url)) continue;
		seenUrls.add(source.url);
		sources.push(source);
	}
	for (const url of sourceUrls) {
		if (seenUrls.has(url)) continue;
		seenUrls.add(url);
		sources.push({ url });
	}

	return {
		callId,
		status: typeof item.status === "string" ? item.status : undefined,
		query,
		queries,
		sources,
	};
}

export function buildWebSearchActivityMessage(searches: SurfacedWebSearch[]): string {
	const sections = searches.map((search, index) => {
		const heading = searches.length > 1 ? `Web search results ${index + 1}` : "Web search results";
		const lines = [heading];
		const queries = search.queries.length > 0 ? search.queries : search.query ? [search.query] : [];
		if (queries.length > 0) {
			lines.push("Queries:");
			for (const query of queries) {
				lines.push(`- ${query}`);
			}
		}
		if (search.sources.length > 0) {
			lines.push("Sources:");
			for (const source of search.sources.slice(0, 5)) {
				lines.push(`- ${source.title ? `${source.title} — ` : ""}${source.url}`);
			}
		}
		return lines.join("\n");
	});

	return sections.join("\n\n");
}

export function buildWebSearchSummaryText(searches: SurfacedWebSearch[]): string {
	return searches.length === 1 ? "Searched the web once" : `Searched the web ${searches.length} times`;
}

function formatImageBytes(bytes: number | undefined): string | undefined {
	if (!Number.isFinite(bytes) || !bytes) return undefined;
	if (bytes < 1024) return `${bytes} B`;
	if (bytes < 1024 * 1024) return `${Math.round(bytes / 102.4) / 10}K`;
	return `${Math.round(bytes / (1024 * 102.4)) / 10}M`;
}

function themeFg(theme: any, token: string, text: string): string {
	try { return theme?.fg?.(token, text) ?? text; } catch { return text; }
}

function themeBold(theme: any, text: string): string {
	try { return theme?.bold?.(text) ?? text; } catch { return text; }
}

function shouldRenderInlineImage(): { ok: boolean; reason?: string } {
	if (process.env.TMUX) return { ok: false, reason: "inline preview disabled in tmux to avoid overlay/stale image artifacts" };
	const protocol = getCapabilities().images;
	if (!protocol) return { ok: false, reason: "terminal image protocol unavailable" };
	return { ok: true };
}

/**
 * An image-generation message. Its preview comes from the cache; a render that
 * finds none starts the file read in the background and shows the message
 * without the image, and the first render after the read shows it.
 */
class ImageGenerationMessage implements Component {
	private built: Container | undefined;
	private builtWithPreview = false;
	private readonly savedImage: SavedGeneratedImage | undefined;
	private readonly messageContent: unknown;
	private readonly options: any;
	private readonly theme: any;
	private readonly previews: ImagePreviewCache;
	constructor(savedImage: SavedGeneratedImage | undefined, messageContent: unknown, options: any, theme: any, previews: ImagePreviewCache) {
		this.savedImage = savedImage;
		this.messageContent = messageContent;
		this.options = options;
		this.theme = theme;
		this.previews = previews;
	}

	render(width: number): readonly string[] {
		const preview = this.savedImage && !this.builtWithPreview ? this.previews.get(this.savedImage.absolutePath) : undefined;
		if (this.savedImage && !this.builtWithPreview && !preview) void this.previews.load(this.savedImage.absolutePath, `image/${this.savedImage.outputFormat}`);
		if (!this.built || preview) {
			this.built = buildImageGenerationContainer(this.savedImage, this.messageContent, this.options, this.theme, preview);
			this.builtWithPreview = Boolean(preview);
		}
		return this.built.render(width);
	}

	invalidate(): void {
		this.built?.invalidate();
	}
}

function buildImageGenerationContainer(savedImage: SavedGeneratedImage | undefined, messageContent: unknown, options: any, theme: any, preview: CachedImagePreview | undefined): Container {
	const container = new Container();
	const type = savedImage?.outputFormat?.toUpperCase() ?? preview?.mimeType?.replace(/^image\//, "").toUpperCase() ?? "IMAGE";
	const dimensions = preview?.widthPx && preview?.heightPx ? `${preview.widthPx}x${preview.heightPx}` : undefined;
	const size = formatImageBytes(preview?.bytes);
	const imageModel = savedImage?.imageModel ? `model ${savedImage.imageModel}` : undefined;
	const meta = [imageModel, type, dimensions, size].filter(Boolean).join(glyphs().dot);
	const label = `${themeFg(theme, "accent", glyphs().bullet)}${themeFg(theme, "text", themeBold(theme, "Image Generation "))}`;
	const pathText = savedImage?.relativePath ?? (typeof messageContent === "string" ? messageContent : "generated image");
	const lines = [`${label}${themeFg(theme, "accent", pathText)}${meta ? themeFg(theme, "dim", `${glyphs().dot}${meta}`) : ""}`];
	if (savedImage?.latestRelativePath) lines.push(`${themeFg(theme, "muted", `  ${treeGlyph("├")}`)}${themeFg(theme, "text", "Latest ")}${themeFg(theme, "accent", savedImage.latestRelativePath)}`);
	if (options?.expanded && savedImage?.revisedPrompt) lines.push(`${themeFg(theme, "muted", `  ${treeGlyph("├")}`)}${themeFg(theme, "text", "Prompt ")}${themeFg(theme, "dim", savedImage.revisedPrompt)}`);
	const inline = shouldRenderInlineImage();
	if (!inline.ok) lines.push(`${themeFg(theme, "muted", `  ${treeGlyph("└")}`)}${themeFg(theme, "warning", inline.reason ?? "inline preview unavailable")}`);
	container.addChild(new Text(lines.join("\n"), 0, 0));
	if (savedImage && preview && inline.ok) {
		container.addChild(new Spacer(1));
		container.addChild(new Image(preview.data, preview.mimeType, { fallbackColor: (text) => themeFg(theme, "dim", text) }, { maxWidthCells: 72, maxHeightCells: options?.expanded ? 24 : 14, filename: savedImage.relativePath }));
	}
	return container;
}

function createInitialAssistantMessage<TApi extends Api>(model: Model<TApi>, providerThinkingLevel: string | undefined): AssistantMessage {
	return {
		role: "assistant",
		content: [],
		api: "openai-codex-responses",
		provider: model.provider,
		model: model.id,
		// The level a later request's configuration_update item replays before this reply.
		...(providerThinkingLevel === undefined ? {} : { providerThinkingLevel }),
		usage: {
			input: 0,
			output: 0,
			cacheRead: 0,
			cacheWrite: 0,
			totalTokens: 0,
			cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
		},
		stopReason: "stop",
		timestamp: Date.now(),
	};
}

function createErrorMessage(message: AssistantMessage, error: unknown, aborted: boolean): AssistantMessage {
	message.stopReason = aborted ? "aborted" : "error";
	message.errorMessage = buildProviderErrorMessage(error);
	return message;
}

export function buildProviderErrorMessage(error: unknown): string {
	const message = error instanceof Error ? error.message : String(error);
	if (/^(?:WebSocket (?:error|closed)|WebSocket stream closed before response\.completed|Stream closed before response\.completed)/.test(message)) {
		return `Connection error: ${message}`;
	}
	return message;
}

function finalizeUsage<TApi extends Api>(model: Model<TApi>, output: AssistantMessage): void {
	output.usage.cost.total = output.usage.cost.input + output.usage.cost.output + output.usage.cost.cacheRead + output.usage.cost.cacheWrite;
}

async function parseErrorResponse(response: Response): Promise<{ message: string; friendlyMessage?: string }> {
	const raw = await response.text();
	let message = raw || response.statusText || "Request failed";
	let friendlyMessage: string | undefined;

	try {
		const parsed = JSON.parse(raw) as { error?: { code?: string; type?: string; plan_type?: string; resets_at?: number; message?: string } };
		const err = parsed?.error;
		if (err) {
			const code = err.code || err.type || "";
			if (/usage_limit_reached|usage_not_included|rate_limit_exceeded/i.test(code) || response.status === 429) {
				const plan = err.plan_type ? ` (${err.plan_type.toLowerCase()} plan)` : "";
				const mins = err.resets_at ? Math.max(0, Math.round((err.resets_at * 1000 - Date.now()) / 60000)) : undefined;
				const when = mins !== undefined ? ` Try again in ~${mins} min.` : "";
				friendlyMessage = `You have hit your ChatGPT usage limit${plan}.${when}`.trim();
			}
			message = err.message || friendlyMessage || message;
		}
	} catch {
		// ignore malformed error bodies
	}

	return { message, friendlyMessage };
}

function createCodexStream<TApi extends Api>(
	model: Model<TApi>,
	context: Context,
	options: SimpleStreamOptions | undefined,
	deps: {
		getCurrentCwd: () => string;
		onImageSaved?: (savedImage: SavedGeneratedImage, imageData: { data: string; mimeType: string }) => void;
		onWebSearchCaptured?: (search: SurfacedWebSearch) => void;
	},
): AssistantMessageEventStream {
	const stream = createAssistantMessageEventStream();
	const requestCwd = deps.getCurrentCwd();

	(async () => {
		const output = createInitialAssistantMessage(model, codexReasoning(model, options).configurationUpdateEffort);
		const requestPrompt = getLatestUserText(context);
		let grammarToolInputProperties: ReadonlyMap<string, string> = new Map();

		try {
			grammarToolInputProperties = createGrammarToolInputProperties(
				declaredTools(resolveRequestTranscript(context, codexCompat(model).supportsMidConvoSystemMessages)),
				codexCompat(model).supportsOpenAIGrammarTools ?? false,
			);
			const apiKey = options?.apiKey || await getEnvApiKeyCompat(model.provider) || "";
			if (!apiKey) {
				throw new Error(`No API key for provider: ${model.provider}`);
			}

			const accountId = extractAccountId(apiKey);
			const cacheSessionId = options?.cacheRetention === "none" ? undefined : options?.sessionId;
			const codexSessionId = clampOpenAIPromptCacheKey(cacheSessionId);
			let body = buildRequestBody(model, context, { ...options, maxTokens: await maxTokensForRequest(model, context, options) } as SimpleStreamOptions);
			const nextBody = await options?.onPayload?.(body, model);
			if (nextBody !== undefined) {
				body = nextBody as ResponsesBody;
			}

			const websocketRequestId = codexSessionId || createCodexRequestId();
			const identityHeaders = codexIdentityHeaders(model, (options as { identity?: unknown } | undefined)?.identity);
			const sseHeaders = buildSSEHeaders(identityHeaders, model.headers, options?.headers, accountId, apiKey, codexSessionId);
			const websocketHeaders = buildWebSocketHeaders(identityHeaders, model.headers, options?.headers, accountId, apiKey, websocketRequestId);
			// A cached WebSocket continuation sends only the new input, so the full body
			// is serialized only when a failure diagnostic or the SSE request needs it.
			let bodyJson: string | undefined;
			const serializedBody = () => (bodyJson ??= JSON.stringify(body));
			const responseHeaderTimeoutMs = responseHeaderTimeoutMsFromOptions(options);
			const transport = options?.transport || "auto";

			if (transport !== "sse") {
				let websocketStarted = false;
				let retriedWebSocketConnectionLimit = false;
				while (true) {
					websocketStarted = false;
					try {
						await processWebSocketStream(
							resolveCodexWebSocketUrl(model.baseUrl),
							body,
							websocketHeaders,
							output,
							stream,
							model,
							() => {
								websocketStarted = true;
							},
							options,
							grammarToolInputProperties,
							cacheSessionId,
							deps,
							requestCwd,
							requestPrompt,
						);
						if (options?.signal?.aborted) {
							throw new Error("Request was aborted");
						}
						finalizeUsage(model, output);
						stream.push({ type: "done", reason: output.stopReason as "stop" | "length" | "toolUse", message: output });
						stream.end();
						return;
					} catch (error) {
						const aborted = options?.signal?.aborted;
						const connectionLimitBeforeStart = !websocketStarted && isWebSocketConnectionLimitReachedError(error);
						if (!aborted && connectionLimitBeforeStart && !retriedWebSocketConnectionLimit) {
							retriedWebSocketConnectionLimit = true;
							continue;
						}
						appendAssistantMessageDiagnostic(
							output,
							createAssistantMessageDiagnostic("provider_transport_failure", error, {
								configuredTransport: transport,
								...(websocketStarted ? {} : { fallbackTransport: "sse" }),
								eventsEmitted: websocketStarted,
								phase: websocketStarted ? "after_message_stream_start" : "before_message_stream_start",
								requestBytes: new TextEncoder().encode(serializedBody()).byteLength,
							}),
						);
						if (transport === "websocket" || transport === "websocket-cached" || websocketStarted) {
							throw error;
						}
						break;
					}
				}
			}

			let response: Response | undefined;
			let lastError: Error | undefined;
			const sseUrl = resolveCodexUrl(model.baseUrl);
			const sseDispatcher = await proxyDispatcherForUrl(sseUrl);
			const compressedBody = await compressRequestBodyZstd(serializedBody());
			if (compressedBody) sseHeaders.set("content-encoding", "zstd");
			const sseBody: Uint8Array | string = compressedBody ?? serializedBody();

			for (let attempt = 0; attempt <= MAX_RETRIES; attempt++) {
				if (options?.signal?.aborted) {
					throw new Error("Request was aborted");
				}

				try {
					response = await fetchWithResponseHeaderTimeout(sseUrl, {
						method: "POST",
						headers: sseHeaders,
						body: sseBody,
						...(sseDispatcher ? { dispatcher: sseDispatcher } : {}),
					} as RequestInit, options?.signal, responseHeaderTimeoutMs, httpIdleTimeoutMsFromOptions(options));

					await options?.onResponse?.({ status: response.status, headers: headersToRecord(response.headers) }, model);

					if (response.ok) {
						break;
					}

					const errorText = await response.text();
					if (attempt < MAX_RETRIES && isRetryableError(response.status, errorText)) {
						await sleep(BASE_DELAY_MS * 2 ** attempt, options?.signal);
						continue;
					}

					const fakeResponse = new Response(errorText, {
						status: response.status,
						statusText: response.statusText,
					});
					const info = await parseErrorResponse(fakeResponse);
					throw new NonRetryableProviderError(withHttpStatusPrefix(response.status, info.friendlyMessage || info.message));
				} catch (error) {
					if (error instanceof NonRetryableProviderError) {
						throw error;
					}
					if (error instanceof Error && (error.name === "AbortError" || error.message === "Request was aborted")) {
						throw new Error("Request was aborted");
					}

					lastError = error instanceof Error ? error : new Error(String(error));
					if (attempt < MAX_RETRIES && !lastError.message.includes("usage limit")) {
						await sleep(BASE_DELAY_MS * 2 ** attempt, options?.signal);
						continue;
					}
					throw lastError;
				}
			}

			if (!response?.ok) {
				throw lastError ?? new Error("Failed after retries");
			}

			if (!response.body) {
				throw new Error("No response body");
			}

			stream.push({ type: "start", partial: output });
			await processCapturedResponsesStream(parseSSE(response), output, stream, model, options, grammarToolInputProperties, deps, requestCwd, requestPrompt);
			finalizeUsage(model, output);

			if (options?.signal?.aborted) {
				throw new Error("Request was aborted");
			}

			stream.push({ type: "done", reason: output.stopReason as "stop" | "length" | "toolUse", message: output });
			stream.end();
		} catch (error) {
			stream.push({
				type: "error",
				reason: (options?.signal?.aborted ? "aborted" : "error") as "aborted" | "error",
				error: createErrorMessage(output, error, !!options?.signal?.aborted),
			});
			stream.end();
		}
	})();

	return stream;
}

export function registerOpenAICodexCustomProvider(pi: ExtensionAPI, options: { getCurrentCwd: () => string }): void {
	const pendingActivities: PendingActivity[] = [];
	const imagePreviewCache = new ImagePreviewCache();
	let pendingFlushTimer: ReturnType<typeof setTimeout> | undefined;

	const flushPendingMessages = () => {
		pendingFlushTimer = undefined;
		const activities = pendingActivities.splice(0, pendingActivities.length);

		for (let index = 0; index < activities.length; index++) {
			const activity = activities[index];
			if (activity.kind === "image") {
				imagePreviewCache.set(activity.savedImage.absolutePath, makeCachedImagePreview(activity.imageData.data, activity.imageData.mimeType));
				pi.sendMessage(
					{
						customType: IMAGE_SAVE_DISPLAY_MESSAGE_TYPE,
						content: [{ type: "text", text: buildGeneratedImageDisplayText(activity.savedImage, { expanded: false }) }],
						display: true,
						details: { savedImages: [activity.savedImage] } satisfies ImageDisplayMessageDetails,
					},
					{ triggerTurn: false },
				);
				continue;
			}

			const searches = [activity.search];
			while (index + 1 < activities.length && activities[index + 1]?.kind === "web-search") {
				searches.push((activities[++index] as QueuedWebSearchActivity).search);
			}
			pi.sendMessage(
				{
					customType: WEB_SEARCH_ACTIVITY_MESSAGE_TYPE,
					content: buildWebSearchActivityMessage(searches),
					display: true,
					details: { searches },
				},
				{ triggerTurn: false },
			);
		}
	};

	const schedulePendingMessageFlush = () => {
		if (pendingFlushTimer || pendingActivities.length === 0) {
			return;
		}
		pendingFlushTimer = setTimeout(flushPendingMessages, 0);
	};

	const clearPendingMessages = () => {
		if (pendingFlushTimer) {
			clearTimeout(pendingFlushTimer);
			pendingFlushTimer = undefined;
		}
		pendingActivities.length = 0;
		imagePreviewCache.clear();
	};

	pi.registerProvider("openai-codex", {
		api: "openai-codex-responses",
		streamSimple: (model, context, streamOptions) =>
			createCodexStream(model, context, streamOptions, {
				getCurrentCwd: options.getCurrentCwd,
				onImageSaved: (savedImage, imageData) => {
					pendingActivities.push({ kind: "image", savedImage, imageData });
				},
				// Web-search provider selection and native rewrite ownership stays in pi-web-tools.
				// Keep this shim focused on capturing native image_generation_call results.
			}),
	});

	pi.on("session_start", async () => {
		clearPendingMessages();
	});

	pi.on("session_shutdown", async () => {
		if (pendingActivities.length > 0) {
			flushPendingMessages();
		}
		clearPendingMessages();
	});

	pi.on("agent_end", async () => {
		schedulePendingMessageFlush();
	});

	pi.registerMessageRenderer<ImageDisplayMessageDetails>(IMAGE_SAVE_DISPLAY_MESSAGE_TYPE, (message, options, theme) => {
		const savedImage = message.details?.savedImages?.[0];
		const textContent = typeof message.content === "string"
			? message.content
			: message.content
					.filter((item) => item.type === "text")
					.map((item) => item.text)
					.join("\n");
		return new ImageGenerationMessage(savedImage, textContent, options, theme, imagePreviewCache);
	});

	pi.registerMessageRenderer<{ searches?: SurfacedWebSearch[] }>(WEB_SEARCH_ACTIVITY_MESSAGE_TYPE, (message, options, theme) => {
		const box = new Box(1, 1, (text) => theme.bg("customMessageBg", text));
		const searches = message.details?.searches ?? [];
		box.addChild(new Text(theme.fg("customMessageLabel", theme.bold(buildWebSearchSummaryText(searches))), 0, 0));
		if (options.expanded) {
			const content = typeof message.content === "string"
				? message.content
				: message.content
						.filter((item) => item.type === "text")
						.map((item) => item.text)
						.join("\n");
			box.addChild(new Text(`\n${theme.fg("customMessageText", content)}`, 0, 0));
		}
		return box;
	});
}
