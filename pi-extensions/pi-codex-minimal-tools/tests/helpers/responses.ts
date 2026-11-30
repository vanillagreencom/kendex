import type { ResponseStreamEvent } from "openai/resources/responses/responses.js";
import type { AssistantMessage, Model } from "@earendil-works/pi-ai";

export async function* asAsyncIterable(events: unknown[]) {
	for (const event of events) yield event as ResponseStreamEvent;
}

export function createAssistantOutput(): AssistantMessage {
	return {
		role: "assistant", content: [], api: "openai-codex-responses",
		provider: "openai-codex", model: "gpt-6-astra",
		usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
		stopReason: "stop", timestamp: 0,
	};
}

export const model: Model<"openai-codex-responses"> = {
	provider: "openai-codex", api: "openai-codex-responses", id: "gpt-6-astra", name: "GPT-6 Astra",
	baseUrl: "https://example.test/backend-api", input: ["text", "image"], reasoning: true,
	cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 272000, maxTokens: 128000,
};

/**
 * Whether the host's own openai-codex provider pins the first effort as the request's
 * effort and sends a configuration_update only on a change. Pi 1.6.1 does
 * (earendil-works/pi#12361) and builds its prompt through `prepareResponsesPrompt`; an
 * older Pi starts every request at medium. The shim always pins the first effort, so a
 * parity row compares the effort fields with Pi only on a host that pins it too.
 */
export const hostPinsInitialEffort: boolean = await import("@earendil-works/pi-ai/api/openai-responses-shared").then(
	(module) => "prepareResponsesPrompt" in module,
	() => false,
);

/** A request body without its effort fields: `reasoning` and the configuration_update input items. */
export function withoutEffort({ reasoning: _reasoning, ...body }: Record<string, unknown>): Record<string, unknown> {
	const input = body.input as Array<{ type?: string }> | undefined;
	return input ? { ...body, input: input.filter((item) => item.type !== "configuration_update") } : body;
}
