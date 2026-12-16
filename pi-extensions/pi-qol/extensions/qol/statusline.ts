import { execFile } from "node:child_process";
import { basename } from "node:path";
import type { ExtensionAPI, ExtensionContext, Theme } from "@earendil-works/pi-coding-agent";
import { truncateToWidth, visibleWidth } from "@earendil-works/pi-tui";
import { subagentStatuslineMarker } from "./agent-statusline.js";
import { buildVisibleMap, stripAnsi } from "./ansi.js";
import { readCavemanBridge, readClaudeBillingIdentityBridge } from "./bridges.js";
import { glyphs } from "./glyphs.js";
import { CAVEMAN_ICON_ACTIVE, CAVEMAN_ICON_INACTIVE } from "./constants.js";
import { settingBoolean, settingNumber } from "./settings.js";

export interface GitState {
	projectName: string;
	branch?: string;
	dirty: boolean;
	inLinkedWorktree: boolean;
}

function repoNameFromRemote(remote: string): string | undefined {
	const trimmed = remote.trim().replace(/\.git$/, "");
	const match = trimmed.match(/([^/:]+)$/);
	return match?.[1];
}

function formatModelName(ctx: ExtensionContext): string {
	const model = ctx.model;
	if (!model) return "no model";
	let name = model.name || model.id;
	name = name.replace(/^Claude\s+/i, "");
	name = name.replace(/^claude[-_]/i, "");
	name = name.replace(/[-_](20\d{6}|latest)$/i, "");
	name = name.replace(/^gpt[-_]/i, "GPT ");
	name = name.replace(/[-_]/g, " ");
	name = name.replace(/\bopus\b/i, "Opus");
	name = name.replace(/\bsonnet\b/i, "Sonnet");
	name = name.replace(/\bhaiku\b/i, "Haiku");
	name = name.replace(/\s+/g, " ").trim();
	name = name.replace(/\b(Opus|Sonnet|Haiku) (\d) (\d)\b/, "$1 $2.$3");
	return name;
}

const PROVIDER_NAMES: Record<string, string> = {
	"github-copilot": "Copilot",
	"openai": "OpenAI",
	"openai-codex": "Codex",
	"anthropic": "Anthropic",
	"pi-claude": "Claude",
	"google": "Google",
	"google-gemini-cli": "Gemini CLI",
	"google-antigravity": "Antigravity",
	"google-vertex": "Vertex AI",
	"amazon-bedrock": "Bedrock",
	"azure-openai-responses": "Azure OpenAI",
	"openrouter": "OpenRouter",
	"vercel-ai-gateway": "Vercel AI Gateway",
	"xai": "xAI",
	"groq": "Groq",
	"cerebras": "Cerebras",
	"mistral": "Mistral",
	"deepseek": "DeepSeek",
	"zai": "Z.AI",
	"ollama": "Ollama",
};

function formatProviderName(provider: string): string {
	const name = stripAnsi(provider).replace(/[\x00-\x1f\x7f]/g, " ").trim();
	return Object.hasOwn(PROVIDER_NAMES, name) ? PROVIDER_NAMES[name] : name.replace(/[-_]+/g, " ").replace(/\b\w/g, (letter) => letter.toUpperCase()).replace(/\s+/g, " ").trim();
}

type ThinkingLevel = "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";
type ThinkingThemeToken = "thinkingOff" | "thinkingMinimal" | "thinkingLow" | "thinkingMedium" | "thinkingHigh" | "thinkingXhigh" | "thinkingMax";
const THINKING_TOKEN: Record<ThinkingLevel, ThinkingThemeToken> = {
	off: "thinkingOff",
	minimal: "thinkingMinimal",
	low: "thinkingLow",
	medium: "thinkingMedium",
	high: "thinkingHigh",
	xhigh: "thinkingXhigh",
	max: "thinkingMax",
};

export function normalizeThinkingLevel(value: string | undefined): ThinkingLevel {
	switch ((value ?? "").toLowerCase()) {
		case "off": return "off";
		case "minimal": return "minimal";
		case "low": return "low";
		case "medium": return "medium";
		case "high": return "high";
		case "xhigh": return "xhigh";
		case "max": return "max";
		default: return "off";
	}
}

export function thinkingThemeToken(value: string | undefined): ThinkingThemeToken {
	return THINKING_TOKEN[normalizeThinkingLevel(value)];
}

function formatWindow(tokens: number | undefined): string {
	if (!tokens || tokens <= 0) return "?";
	if (tokens >= 1_000_000) {
		const value = tokens / 1_000_000;
		return `${Number.isInteger(value) ? value.toFixed(0) : value.toFixed(1)}M`;
	}
	if (tokens >= 1_000) {
		const value = tokens / 1_000;
		return `${Number.isInteger(value) ? value.toFixed(0) : value.toFixed(1)}k`;
	}
	return `${tokens}`;
}

function statuslineContextInfo(ctx: ExtensionContext): { label: string; percent: number | null } {
	const usage = ctx.getContextUsage();
	const contextWindow = usage?.contextWindow ?? ctx.model?.contextWindow ?? 0;
	if (typeof usage?.percent !== "number") return { label: formatWindow(contextWindow), percent: null };
	const usedPercent = Math.max(0, Math.min(100, Math.round(usage.percent)));
	return { label: formatWindow(contextWindow), percent: 100 - usedPercent };
}

/** The account segment for an active Claude-bridge model, or "" otherwise.
 *  A lane can retain its last Claude identity after the user selects another
 *  provider, which does not bill that account. The Claude bridge owns the
 *  judgement of what counts as a confirmed login; this reads its answer and
 *  displays it only beside its model. */
function accountLabel(ctx: ExtensionContext): string {
	if (!settingBoolean("statusline.showAccount", true, ctx.cwd)) return "";
	if (ctx.model?.provider !== "pi-claude") return "";
	return readClaudeBillingIdentityBridge()?.currentLoginEmail(ctx.sessionManager.getSessionId()) ?? "";
}

function gitBadge(state: GitState, showDirtyMarker: boolean): string {
	if (!state.branch) return "";
	const icon = state.inLinkedWorktree || state.branch !== "main" ? `🌳 ${state.branch}` : "🦀";
	return ` (${icon}${state.dirty && showDirtyMarker ? "*" : ""})`;
}

export function makeFallbackGitState(cwd: string): GitState {
	return { projectName: basename(cwd), dirty: false, inLinkedWorktree: false };
}

async function runGit(pi: ExtensionAPI, cwd: string, args: string[]): Promise<string | undefined> {
	try {
		const result = await pi.exec("git", ["-C", cwd, ...args], { timeout: settingNumber("gitRefreshTimeoutMs", 1500, cwd) });
		if (result.code !== 0) return undefined;
		const stdout = result.stdout.trim();
		return stdout.length > 0 ? stdout : undefined;
	} catch {
		return undefined;
	}
}

export async function refreshGitState(pi: ExtensionAPI, ctx: ExtensionContext): Promise<GitState> {
	const cwd = ctx.cwd;
	const topLevel = await runGit(pi, cwd, ["rev-parse", "--show-toplevel"]);
	if (!topLevel) return makeFallbackGitState(cwd);
	const [remote, worktreesRaw, branchRaw, shortHead, diffExit] = await Promise.all([
		runGit(pi, cwd, ["remote", "get-url", "origin"]),
		runGit(pi, cwd, ["worktree", "list", "--porcelain"]),
		runGit(pi, cwd, ["branch", "--show-current"]),
		runGit(pi, cwd, ["rev-parse", "--short", "HEAD"]),
		pi.exec("git", ["-C", cwd, "diff-index", "--quiet", "HEAD", "--"], { timeout: settingNumber("gitRefreshTimeoutMs", 1500, cwd) })
			.then((result) => result.code)
			.catch(() => 0),
	]);
	const firstWorktreeLine = worktreesRaw?.split("\n").find((line) => line.startsWith("worktree "));
	const mainWorktree = firstWorktreeLine?.slice("worktree ".length).trim();
	const inLinkedWorktree = Boolean(mainWorktree && mainWorktree !== topLevel);
	const projectName = repoNameFromRemote(remote ?? "") ?? basename(mainWorktree || topLevel);
	const branch = branchRaw || shortHead;
	return { projectName, branch, dirty: diffExit === 1, inLinkedWorktree };
}

export function normalizedSessionName(pi: ExtensionAPI): string | undefined {
	const name = pi.getSessionName();
	if (!name) return undefined;
	const normalized = stripAnsi(name).replace(/[\x00-\x1f\x7f]/g, " ").replace(/\s+/g, " ").trim();
	return normalized || undefined;
}

export function sessionNameHeader(width: number, pi: ExtensionAPI, theme: Pick<Theme, "fg" | "bg">): string[] {
	const name = normalizedSessionName(pi);
	if (!name || width < 4) return [];
	const prefixPlain = "Session ";
	const prefix = theme.fg("muted", prefixPlain);
	const innerWidth = Math.max(1, width - visibleWidth(prefixPlain) - 2);
	const inner = truncateToWidth(name, innerWidth, glyphs().ellipsis);
	const plain = ` ${inner} `;
	const badge = theme.bg("selectedBg", theme.fg("text", plain));
	return [truncateToWidth(`${prefix}${badge}`, width, "")];
}

export function formatTmuxSessionTitle(sessionName: string): string {
	return `${glyphs().prompt} ${sessionName}`;
}

export function tmuxPaneTarget(): string | undefined {
	return process.env.TMUX && process.env.TMUX_PANE ? process.env.TMUX_PANE : undefined;
}

export function readTmuxPaneTitle(target: string, callback: (title: string | undefined) => void): void {
	execFile("tmux", ["display-message", "-p", "-t", target, "#{pane_title}"], { timeout: 1000 }, (error, stdout) => callback(error ? undefined : stdout.replace(/\r?\n$/, "")));
}

export function readTmuxWindowOption(target: string, option: string, callback: (value: string | undefined) => void): void {
	execFile("tmux", ["show-options", "-wqv", "-t", target, option], { timeout: 1000 }, (error, stdout) => callback(error ? undefined : stdout.replace(/\r?\n$/, "")));
}

export function setTmuxPaneTitle(target: string, title: string): void {
	execFile("tmux", ["select-pane", "-t", target, "-T", title], { timeout: 1000 }, () => undefined);
}

export function setTmuxWindowOption(target: string, option: string, value: string): void {
	execFile("tmux", ["set-option", "-wq", "-t", target, option, value], { timeout: 1000 }, () => undefined);
}

export function readTmuxWindowName(target: string, callback: (name: string | undefined) => void): void {
	execFile("tmux", ["display-message", "-p", "-t", target, "#{window_name}"], { timeout: 1000 }, (error, stdout) => callback(error ? undefined : stdout.replace(/\r?\n$/, "")));
}

export function setTmuxWindowName(target: string, name: string): void {
	execFile("tmux", ["rename-window", "-t", target, name], { timeout: 1000 }, () => undefined);
}

function cavemanIconTone(mode: string, active: boolean): "muted" | "text" | "success" | "thinkingHigh" | "error" {
	if (!active) return "muted";
	switch (mode) {
		case "micro": return "text";
		case "lite": return "success";
		case "full": return "thinkingHigh";
		case "ultra": return "error";
		default: return "muted";
	}
}

export function renderStatusLine(width: number, ctx: ExtensionContext, git: GitState, pi: ExtensionAPI, theme: Pick<Theme, "fg">, workingIndicator = ""): string {
	const { label: contextLabel, percent } = statuslineContextInfo(ctx);
	const provider = settingBoolean("statusline.showProvider", true, ctx.cwd) && ctx.model ? formatProviderName(ctx.model.provider) : "";
	const projectChunk = `${git.projectName}${gitBadge(git, settingBoolean("showDirtyMarker", true, ctx.cwd))} ${provider ? `${provider} / ` : ""}${formatModelName(ctx)}`;
	const workingPrefix = workingIndicator ? `${workingIndicator} ` : "";
	const statusSeparator = " / ";
	const thinkingLevel = normalizeThinkingLevel(pi.getThinkingLevel());
	const thinkingChunk = thinkingLevel;
	const contextChunk = ` ${contextLabel}`;
	const account = accountLabel(ctx);
	const cavemanBridge = readCavemanBridge();
	const cavemanVisible = !!cavemanBridge && (cavemanBridge.isStatusBadgeEnabled?.(ctx.cwd) ?? true);
	const caveman = cavemanVisible ? cavemanBridge : undefined;
	const cavemanActive = caveman?.isActive() ?? false;
	const cavemanGlyph = caveman ? (cavemanActive ? CAVEMAN_ICON_ACTIVE : CAVEMAN_ICON_INACTIVE) : "";
	const cavemanTone = cavemanIconTone(caveman?.getMode() ?? "off", cavemanActive);
	const contextSeparator = caveman ? ` ${statusSeparator}` : "";
	const statusGlyphs = glyphs(ctx.cwd);
	const percentPlain = percent === null ? `${statusGlyphs.ellipsis}%` : `${percent}%`;
	const subagentMarker = subagentStatuslineMarker(ctx.cwd);
	const rightPlain = subagentMarker ? `${percentPlain} ${subagentMarker.plain}` : percentPlain;
	const percentColor = percent === null ? "muted" : percent <= 15 ? "error" : percent <= 30 ? "warning" : "success";
	const separatorColored = theme.fg("muted", statusSeparator);
	const thinkingToken = thinkingThemeToken(thinkingLevel) as Parameters<Theme["fg"]>[0];
	const accountColored = account ? `${separatorColored}${theme.fg("muted", account)}` : "";
	const leftColored = caveman
		? `${theme.fg("accent", projectChunk)}${separatorColored}${theme.fg(thinkingToken, thinkingChunk)}${separatorColored}${theme.fg(cavemanTone, cavemanGlyph)}${theme.fg("muted", contextSeparator)}${theme.fg("accent", contextChunk.trimStart())}${accountColored}`
		: `${theme.fg("accent", projectChunk)}${separatorColored}${theme.fg(thinkingToken, thinkingChunk)}${theme.fg("accent", contextChunk)}${accountColored}`;
	const percentColored = theme.fg(percentColor, percentPlain);
	const right = subagentMarker ? `${percentColored} ${subagentMarker.styled}` : percentColored;
	const left = workingPrefix + leftColored;
	const gapWidth = width - visibleWidth(left) - visibleWidth(rightPlain) - 2;
	if (gapWidth >= 1) {
		const filled = percent === null ? 0 : Math.round(gapWidth * (percent / 100));
		const empty = Math.max(0, gapWidth - filled);
		const bar = " ".repeat(empty) + theme.fg("warning", statusGlyphs.line.repeat(filled));
		return `${left} ${bar} ${right}`;
	}

	// Pi's activity indicator separates its styled spinner from the message with a space.
	const indicator = buildVisibleMap(workingIndicator);
	const activitySeparator = indicator.text.indexOf(" ");
	const spinner = activitySeparator < 0
		? workingIndicator
		: truncateToWidth(workingIndicator, visibleWidth(indicator.text.slice(0, activitySeparator)), "");
	const spinnerWidth = visibleWidth(spinner);
	const percentWidth = visibleWidth(percentPlain);
	// At minimum the spinner and percentage share one separator, which the screen judge reads.
	let remaining = width - spinnerWidth - 1 - percentWidth;
	if (remaining < 0) {
		if (spinner) return spinnerWidth <= width ? spinner : "";
		return width === percentWidth ? percentColored : "";
	}

	const ellipsis = statusGlyphs.ellipsis;
	const ellipsisWidth = visibleWidth(ellipsis);
	let badge = "";
	if (subagentMarker) {
		const badgeBudget = remaining - 1;
		const fullBadgeWidth = visibleWidth(subagentMarker.plain);
		if (badgeBudget >= fullBadgeWidth - 1 || badgeBudget > ellipsisWidth) {
			// The leading badge space is part of the judge's separator. The trailing space is padding.
			const suffix = badgeBudget >= fullBadgeWidth - 1 ? "" : ellipsis;
			const fitsWithPadding = badgeBudget >= fullBadgeWidth;
			const styledBadge = fitsWithPadding
				? subagentMarker.styled
				: truncateToWidth(subagentMarker.styled, badgeBudget, suffix);
			badge = ` ${styledBadge}`;
			remaining -= 1 + (fitsWithPadding ? fullBadgeWidth : visibleWidth(styledBadge));
		}
	}

	let leading = spinner;
	if (activitySeparator >= 0) {
		const activity = workingIndicator.slice(indicator.rawIndexByVisibleIndex[activitySeparator + 1]);
		const activityBudget = remaining - 1;
		if (visibleWidth(activity) <= activityBudget || activityBudget > ellipsisWidth) {
			const message = truncateToWidth(activity, activityBudget, ellipsis);
			leading += ` ${message}`;
			remaining -= 1 + visibleWidth(message);
		}
	}
	const detailBudget = remaining - (leading ? 1 : 0);
	if (detailBudget > 0) {
		const details = truncateToWidth(leftColored, detailBudget, "", true);
		leading += leading ? ` ${details}` : details;
	}
	return `${leading} ${percentColored}${badge}`;
}
