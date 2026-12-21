import { AsyncLocalStorage } from "node:async_hooks";
import * as piAi from "@earendil-works/pi-ai";
import type { ModelInfo } from "@anthropic-ai/claude-agent-sdk";
import { resolveGetModels } from "./pi-ai-compat.js";

export type BridgeModelMetadata = {
	id: string;
	name: string;
	reasoning: boolean;
	thinkingLevelMap?: piAi.ThinkingLevelMap;
	input: ("text" | "image")[];
	contextWindow: number;
	maxTokens: number;
};

// Pi supplies catalog metadata. Claude Code owns its safety fallback.
export function buildModels(piAiModels: readonly BridgeModelMetadata[]) {
	return piAiModels.map(({ id, name, reasoning, input, contextWindow, maxTokens, thinkingLevelMap }) => ({
		id, name, reasoning, input, contextWindow, maxTokens, thinkingLevelMap,
		cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
	}));
}
const getModels = await resolveGetModels(piAi);
export const MODELS = buildModels(getModels("anthropic"));

// SDK callbacks and retry re-entry keep their provider catalog across lane changes.
const requestCatalog = new AsyncLocalStorage<readonly BridgeModelMetadata[]>();

export function withBridgeModels<T>(models: readonly BridgeModelMetadata[], run: () => T): T {
	return requestCatalog.run(models, run);
}

export function currentBridgeModels(): readonly BridgeModelMetadata[] {
	return requestCatalog.getStore() ?? MODELS;
}

export function modelDisplayName(modelId: string): string {
	return currentBridgeModels().find((model) => model.id === modelId)?.name ?? modelId;
}

function modelFamilyAndVersion(id: string) {
	const match = /^claude-([a-z]+)(?:-(\d+)(?:-(\d{1,2})(?=-|$))?)?(?:-|$)/u.exec(id);
	return match && { family: match[1], version: Number(match[2] ?? 0) * 100 + Number(match[3] ?? 0) };
}

function nearestCatalogModel(id: string, catalog: readonly BridgeModelMetadata[]) {
	const target = modelFamilyAndVersion(id);
	let nearest: BridgeModelMetadata | undefined;
	let distance = Infinity;
	let smallest: BridgeModelMetadata | undefined;
	for (const model of catalog) {
		if (!smallest || model.contextWindow < smallest.contextWindow ||
			(model.contextWindow === smallest.contextWindow && model.maxTokens < smallest.maxTokens)) smallest = model;
		const candidate = modelFamilyAndVersion(model.id);
		if (!candidate || candidate.family !== target?.family) continue;
		const gap = target.version ? Math.abs(target.version - candidate.version) : -candidate.version;
		if (gap < distance) {
			nearest = model;
			distance = gap;
		}
	}
	// An older Pi may predate a whole Claude family. Use its smallest known
	// limits until the host has a closer reference.
	return nearest ?? smallest;
}

export function mergeBridgeModels(
	bundled: readonly BridgeModelMetadata[],
	live: readonly BridgeModelMetadata[],
	supported: readonly ModelInfo[],
) {
	const catalog = new Map(bundled.map((model) => [model.id, model]));
	for (const model of live) catalog.set(model.id, model);
	const reference = [...catalog.values()];
	const rows = new Map<string, ModelInfo>();
	for (const row of supported) {
		const id = row.resolvedModel ?? row.value;
		const previous = rows.get(id);
		if (!previous || row.value === id || previous.value === "default") rows.set(id, row);
	}
	for (const [id, row] of rows) {
		const existing = catalog.get(id);
		if (existing && row.value !== id) continue;
		const metadata = existing ?? nearestCatalogModel(id, reference);
		if (!metadata) continue;
		let thinkingLevelMap = metadata.thinkingLevelMap;
		if (row.supportedEffortLevels) {
			const efforts = new Set(row.supportedEffortLevels);
			const inherited = thinkingLevelMap as { off?: string | null } | undefined;
			thinkingLevelMap = {
				off: existing ? inherited?.off : null,
				minimal: null,
				low: efforts.has("low") ? "low" : null,
				medium: efforts.has("medium") ? "medium" : null,
				high: efforts.has("high") ? "high" : null,
				xhigh: efforts.has("xhigh") ? "xhigh" : null,
				max: efforts.has("max") ? "max" : null,
			};
		} else if (!existing && metadata.reasoning) {
			const inherited = typeof thinkingLevelMap === "object" ? thinkingLevelMap : undefined;
			thinkingLevelMap = { ...inherited, off: null };
		}
		catalog.set(id, {
			...metadata, id, name: row.displayName, thinkingLevelMap,
			reasoning: metadata.reasoning || Boolean(row.supportedEffortLevels?.length),
		});
	}
	return buildModels([...catalog.values()]).map((model) => ({
		...model,
		offeredByAccount: rows.has(model.id),
	}));
}
