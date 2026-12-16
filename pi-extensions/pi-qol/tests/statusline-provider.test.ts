import { afterEach, beforeEach, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { visibleWidth } from "@earendil-works/pi-tui";
import { stripAnsi } from "../extensions/qol/ansi.ts";
import { clearPackageConfigCache } from "../extensions/qol/package-config.ts";
import { renderStatusLine } from "../extensions/qol/statusline.ts";

let workdir = "";
const originalAgentDir = process.env.PI_CODING_AGENT_DIR;
const originalChildAgent = process.env.PI_SUBAGENT_CHILD_AGENT;
const theme = { fg: (_token: string, text: string) => text };
const git = { dirty: false, inLinkedWorktree: false, projectName: "kendex" };
const pi = { getThinkingLevel: () => "medium" } as ExtensionAPI;

function config(showProvider?: boolean) {
	writeFileSync(join(workdir, "settings.json"), JSON.stringify({ kendex: { extensionManager: { config: {
		"@vanillagreen/pi-qol": showProvider === undefined ? {} : { "statusline.showProvider": showProvider },
	} } } }));
	// What pi-extension-manager's settings-changed event does after a write.
	clearPackageConfigCache();
}

function context(provider?: string): ExtensionContext {
	return {
		cwd: workdir,
		getContextUsage: () => ({ contextWindow: 1_000_000, percent: 5 }),
		model: provider === undefined ? undefined : { provider, id: "gpt-6-astra", name: "GPT 6 Astra" },
	} as ExtensionContext;
}

beforeEach(() => {
	workdir = mkdtempSync(join(tmpdir(), "qol-provider-"));
	mkdirSync(join(workdir, ".pi"));
	process.env.PI_CODING_AGENT_DIR = workdir;
	clearPackageConfigCache();
	delete process.env.PI_SUBAGENT_CHILD_AGENT;
	config(true);
});

afterEach(() => {
	rmSync(workdir, { recursive: true, force: true });
	if (originalAgentDir === undefined) delete process.env.PI_CODING_AGENT_DIR;
	else process.env.PI_CODING_AGENT_DIR = originalAgentDir;
	if (originalChildAgent === undefined) delete process.env.PI_SUBAGENT_CHILD_AGENT;
	else process.env.PI_SUBAGENT_CHILD_AGENT = originalChildAgent;
	clearPackageConfigCache();
});

const rows = [
	["github-copilot", "Copilot"], ["openai", "OpenAI"], ["openai-codex", "Codex"],
	["pi-claude", "Claude"], ["anthropic", "Anthropic"], ["google-vertex", "Vertex AI"],
	["amazon-bedrock", "Bedrock"], ["openrouter", "OpenRouter"], ["xai", "xAI"],
	["team_proxy-east", "Team Proxy East"], ["MyProxy", "MyProxy"], ["constructor", "Constructor"],
];
for (const [provider, label] of rows) {
	test(`provider label: ${provider}`, () => {
		expect(renderStatusLine(120, context(provider), git, pi, theme).startsWith(`kendex ${label} / GPT 6 Astra / medium 1M`)).toBe(true);
	});
}

for (const enabled of [undefined, false, true]) {
	test(`persisted provider toggle: ${enabled}`, () => {
		config(enabled);
		const expected = enabled !== false ? "Copilot / " : "";
		expect(renderStatusLine(120, context("github-copilot"), git, pi, theme).startsWith(`kendex ${expected}GPT 6 Astra`)).toBe(true);
	});
}

test("provider follows model selection and persisted settings without reload", () => {
	const ctx = context("github-copilot");
	expect(renderStatusLine(120, ctx, git, pi, theme)).toContain("Copilot / GPT 6 Astra");
	ctx.model = context("openai-codex").model;
	expect(renderStatusLine(120, ctx, git, pi, theme)).toContain("Codex / GPT 6 Astra");
	config(false);
	expect(renderStatusLine(120, ctx, git, pi, theme)).not.toContain("Codex / ");
});

test("no selected model has no dangling provider separator", () => {
	expect(renderStatusLine(120, context(), git, pi, theme).startsWith("kendex no model / medium")).toBe(true);
});

test.each([
	{ percent: 5, agent: undefined, reading: "95%" },
	{ percent: null, agent: "scout", reading: "…%  scout " },
])("fleet status line keeps $reading at 80 columns", ({ percent, agent, reading }) => {
	if (agent !== undefined) process.env.PI_SUBAGENT_CHILD_AGENT = agent;
	const fleet = { projectName: "fleet", branch: "verify-flt-2104-box-3", dirty: false, inLinkedWorktree: true };
	const ctx = {
		cwd: workdir,
		getContextUsage: () => ({ contextWindow: 1_000_000, percent, tokens: percent === null ? null : 50_000 }),
		model: { provider: "vercel-ai-gateway", id: "gemini-4-neon", name: "Gemini 4 Neon" },
	} as ExtensionContext;
	const line = stripAnsi(renderStatusLine(80, ctx, fleet, pi, theme));
	expect(visibleWidth(line)).toBeLessThanOrEqual(80);
	expect(line).toStartWith("fleet (🌳 verify-flt-2104-box-3) Vercel AI Gateway / Gemini 4 Neon");
	expect(line).toEndWith(reading);
});

for (const width of [0, 1, 12, 40, 120]) {
	test(`spinner prefix and provider fit width ${width}`, () => {
		const line = stripAnsi(renderStatusLine(width, context("github-copilot"), git, pi, theme, "●"));
		expect(visibleWidth(line)).toBeLessThanOrEqual(width);
		if (width === 1) expect(line).toBe("●");
		if (width >= 12) {
			expect(line).toStartWith("● kendex ");
			expect(line).toEndWith("95%");
		}
	});
}
