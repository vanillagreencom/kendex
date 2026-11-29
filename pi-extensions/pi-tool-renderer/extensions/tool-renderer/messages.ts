import { getMarkdownTheme, keyText, type ExtensionAPI, type ExtensionContext } from "@earendil-works/pi-coding-agent";
import { Markdown, Text } from "@earendil-works/pi-tui";

import {
	ANSI_FG_RESET,
	ansiGreen,
	ansiPartsFromStyled,
	ansiRed,
	applyBaseTextFg,
	isThinkingOnlyAssistantMessage,
	stableRenderWidth,
	trimOuterBlankLinesAroundRules,
	trimThinkingOnlyAssistantLines,
	trimTrailingBlankLines,
	truncateAnsi,
	visibleWidth,
	wrapTextWithAnsi,
} from "./ansi.js";
import { readkendexConfig, settingBoolean } from "./settings.js";
import { frameGlyphs, glyphs } from "./glyphs.js";
import { FALLBACK_THEME, stackPrefix, toolLabel, treeConnector } from "./theme.js";
import { makeTruncatedLines } from "./text.js";

const USER_MESSAGE_PATCH_SYMBOL = Symbol.for("kendex.pi-tool-renderer.user-message-patch");
const USER_MESSAGE_BOX_STATE_SYMBOL = Symbol.for("kendex.pi-tool-renderer.user-message-box-state");
const ASSISTANT_MESSAGE_PATCH_SYMBOL = Symbol.for("kendex.pi-tool-renderer.assistant-message-patch");
const CUSTOM_MESSAGE_SPACING_PATCH_SYMBOL = Symbol.for("kendex.pi-tool-renderer.custom-message-spacing-patch");
const COMPACTION_SUMMARY_RENDERER_PATCH_SYMBOL = Symbol.for("kendex.pi-tool-renderer.compaction-summary-renderer-patch");
const SKILL_INVOCATION_RENDERER_PATCH_SYMBOL = Symbol.for("kendex.pi-tool-renderer.skill-invocation-renderer-patch");
const MARKDOWN_CODE_BLOCK_PATCH_SYMBOL = Symbol.for("kendex.pi-tool-renderer.markdown-code-block-patch");

const OSC133_ZONE_START = "\x1b]133;A\x07";
const OSC133_ZONE_END = "\x1b]133;B\x07";
const OSC133_ZONE_FINAL = "\x1b]133;C\x07";

interface PromptZoneMarkers {
	end: boolean;
	final: boolean;
	start: boolean;
}

function stripPromptZoneMarkers(lines: string[]): { lines: string[]; markers: PromptZoneMarkers } {
	const markers: PromptZoneMarkers = { end: false, final: false, start: false };
	const stripped = lines.map((line) => {
		let next = line;
		if (next.includes(OSC133_ZONE_START)) {
			markers.start = true;
			next = next.split(OSC133_ZONE_START).join("");
		}
		if (next.includes(OSC133_ZONE_END)) {
			markers.end = true;
			next = next.split(OSC133_ZONE_END).join("");
		}
		if (next.includes(OSC133_ZONE_FINAL)) {
			markers.final = true;
			next = next.split(OSC133_ZONE_FINAL).join("");
		}
		return next;
	});
	return { lines: stripped, markers };
}

function applyPromptZoneMarkers(lines: string[], markers: PromptZoneMarkers): string[] {
	if (lines.length === 0) return lines;
	const marked = [...lines];
	if (markers.start) marked[0] = `${OSC133_ZONE_START}${marked[0] ?? ""}`;
	const endPrefix = `${markers.end ? OSC133_ZONE_END : ""}${markers.final ? OSC133_ZONE_FINAL : ""}`;
	if (endPrefix) {
		const last = marked.length - 1;
		marked[last] = `${endPrefix}${marked[last] ?? ""}`;
	}
	return marked;
}

function renderUserMessageBorder(lines: string[], width: number, theme: any, cwd?: string, forcePromptZone = false): string[] {
	if (lines.length === 0 || width < 4) return lines;
	// Pi wraps user messages with OSC 133 prompt-zone markers. With compact
	// padding, a single-line message can carry start/end/final markers on the
	// content row; terminals that honor OSC 133 then treat the middle of the box
	// as prompt chrome. Strip those markers from the body and rewrap the whole
	// framed card so the terminal sees one stable prompt zone.
	const unwrapped = stripPromptZoneMarkers(lines);
	if (forcePromptZone) {
		unwrapped.markers.start = true;
		unwrapped.markers.end = true;
		unwrapped.markers.final = true;
	}
	const innerWidth = Math.max(1, width - 2);
	const frame = frameGlyphs(cwd);
	const prompt = glyphs(cwd).prompt;
	const border = (text: string) => ansiGreen(text);
	const marker = (text: string) => ansiRed(text);
	const topBorder = () => {
		if (innerWidth < 5) return border(frame.h.repeat(innerWidth));
		const left = `${frame.h} `;
		const right = ` ${frame.h.repeat(Math.max(0, innerWidth - visibleWidth(left) - visibleWidth(prompt) - 1))}`;
		return `${border(left)}${marker(prompt)}${border(right)}`;
	};
	const bodyLeftPadding = " ";
	const bodyContentWidth = Math.max(1, innerWidth - visibleWidth(bodyLeftPadding));
	const fitLine = (line: string) => {
		const clipped = truncateAnsi(line, bodyContentWidth);
		return applyBaseTextFg(clipped, theme) + " ".repeat(Math.max(0, bodyContentWidth - visibleWidth(clipped)));
	};

	return applyPromptZoneMarkers([
		`${border(frame.tl)}${topBorder()}${border(frame.tr)}`,
		...unwrapped.lines.map((line) => `${border(frame.v)}${bodyLeftPadding}${fitLine(line)}${border(frame.v)}`),
		`${border(frame.bl)}${border(frame.h.repeat(innerWidth))}${border(frame.br)}`,
	], unwrapped.markers);
}

function safeCtxCwd(ctx?: ExtensionContext): string {
	try {
		return ctx?.cwd ?? process.cwd();
	} catch {
		return process.cwd();
	}
}

function safeCtxHasUI(ctx?: ExtensionContext): boolean {
	try {
		return Boolean(ctx?.hasUI);
	} catch {
		return false;
	}
}

function safeCtxTheme(ctx?: ExtensionContext): any {
	try {
		if (!ctx?.hasUI) return FALLBACK_THEME;
		return ctx.ui?.theme ?? FALLBACK_THEME;
	} catch {
		return FALLBACK_THEME;
	}
}

export const __test = { applyPromptZoneMarkers, renderRawUserMessageLines, renderStyledCodeBlock, renderUserMessageBorder, safeCtxCwd, safeCtxHasUI, safeCtxTheme, stripPromptZoneMarkers };

function appendUserMessageBreak(lines: string[], width: number, cwd?: string): string[] {
	if (lines.length === 0 || !settingBoolean("userMessageTrailingBlankLine", true, cwd)) return lines;
	// A visual blank row does not need to fill the terminal width. Keeping it empty
	// avoids writing a printable character into the last column, which can trigger
	// auto-wrap/scroll flashes in tmux and some terminal emulators when streaming
	// output is already sitting on the bottom row.
	return [...lines, ""];
}

interface UserMessagePatchState {
	activeCtx?: ExtensionContext;
	originalRender: (width: number) => string[];
	originalInvalidate?: (this: object) => void;
}

const USER_LAYOUT_MAX_CHARS = 64 * 1024;
interface UserMessageLayout {
	text: string;
	theme: unknown;
	markdownTheme: unknown;
	settings: unknown;
	markdown: Markdown;
	width?: number;
	lines?: string[];
	framed?: { width: number; lines: string[] };
}
// One layout per displayed message, released with the message: every frame redraws every message.
let userMessageLayouts = new WeakMap<object, UserMessageLayout>();

function userLinesFitCache(lines: string[]): boolean {
	return lines.reduce((size, line) => size + line.length, 0) <= USER_LAYOUT_MAX_CHARS;
}

function renderRawUserMessageLines(component: any, width: number, theme: any, cwd?: string): string[] | undefined {
	const text = typeof component?.text === "string" ? component.text : undefined;
	if (text === undefined) return undefined;
	const markdownTheme = component?.markdownTheme;
	const settings = readkendexConfig(cwd);
	let layout = userMessageLayouts.get(component);
	if (!layout || layout.theme !== theme || layout.markdownTheme !== markdownTheme || layout.settings !== settings) {
		layout = {
			text, theme, markdownTheme, settings,
			markdown: new Markdown(text, 0, 0, markdownTheme ?? getMarkdownTheme(),
				{ color: (content: string) => theme.fg("userMessageText", content) },
				{ preserveOrderedListMarkers: true, preserveBackslashEscapes: true }),
		};
	} else if (layout.text !== text) {
		layout.markdown.setText(text);
		layout.text = text;
		layout.lines = undefined;
	}
	if (layout.lines && layout.width === width) return layout.lines;
	const lines = layout.markdown.render(width);
	if (text.length <= USER_LAYOUT_MAX_CHARS && userLinesFitCache(lines)) {
		layout.width = width;
		layout.lines = lines;
		layout.framed = undefined;
		userMessageLayouts.set(component, layout);
	} else {
		userMessageLayouts.delete(component);
	}
	return lines;
}

function renderFramedUserMessage(component: object, rawLines: string[], width: number, draw: () => string[]): string[] {
	const layout = userMessageLayouts.get(component);
	if (layout?.lines !== rawLines) return draw();
	if (layout.framed?.width === width) return layout.framed.lines;
	const lines = draw();
	layout.framed = userLinesFitCache(lines) ? { width, lines } : undefined;
	return lines;
}

export function installUserMessageRenderer(pi: ExtensionAPI, UserMessageComponent: any): void {
	const prototype = UserMessageComponent?.prototype as Record<PropertyKey, unknown> | undefined;
	if (!prototype || typeof prototype.render !== "function") return;

	let state = prototype[USER_MESSAGE_PATCH_SYMBOL] as UserMessagePatchState | undefined;
	if (!state) {
		state = {
			originalRender: prototype.render as (width: number) => string[],
		};
		prototype[USER_MESSAGE_PATCH_SYMBOL] = state;
		state.originalInvalidate = prototype.invalidate as UserMessagePatchState["originalInvalidate"];
		prototype.invalidate = function invalidateUserMessageLayout(this: object): void {
			const layout = userMessageLayouts.get(this);
			if (layout) {
				layout.lines = undefined;
				layout.framed = undefined;
				layout.markdown.invalidate();
			}
			state!.originalInvalidate?.call(this);
		};
		prototype.render = function compactUserMessageRender(this: any, width: number): string[] {
			const ctx = state?.activeCtx;
			const cwd = safeCtxCwd(ctx);
			const hasUI = safeCtxHasUI(ctx);
			const compact = hasUI && settingBoolean("compactUserMessages", true, cwd);

			if (compact && width >= 4) {
				const theme = safeCtxTheme(ctx);
				const frameWidth = stableRenderWidth(width, cwd);
				const rawLines = renderRawUserMessageLines(this, Math.max(1, frameWidth - 2), theme, cwd);
				if (rawLines) {
					return renderFramedUserMessage(this, rawLines, frameWidth, () =>
						appendUserMessageBreak(renderUserMessageBorder(rawLines, frameWidth, theme, cwd, true), width, cwd));
				}
			}

			const box = this?.contentBox;
			if (box && hasUI) {
				const paddingY = compact ? 0 : 1;
				const boxState = compact ? `${paddingY}:border:ansi-green:text:pi-red:left` : `${paddingY}:background:userMessageBg`;

				if (box[USER_MESSAGE_BOX_STATE_SYMBOL] !== boxState) {
					box.paddingY = paddingY;
					if (compact) {
						box.setBgFn?.(undefined);
					} else {
						box.setBgFn?.((content: string) => {
							const theme = safeCtxTheme(state?.activeCtx);
							if (!theme?.bg) return content;
							try {
								return theme.bg("userMessageBg", content);
							} catch {
								return content;
							}
						});
					}
					box.invalidateCache?.();
					box[USER_MESSAGE_BOX_STATE_SYMBOL] = boxState;
				}

				if (compact && width >= 4) {
					const theme = safeCtxTheme(ctx);
					const frameWidth = stableRenderWidth(width, cwd);
					const lines = state!.originalRender.call(this, Math.max(1, frameWidth - 2));
					return appendUserMessageBreak(renderUserMessageBorder(lines, frameWidth, theme, cwd), width, cwd);
				}
			}

			return appendUserMessageBreak(state!.originalRender.call(this, width), width, cwd);
		};
	}

	pi.on("session_start", (_event: any, ctx: ExtensionContext) => {
		state!.activeCtx = ctx;
	});
	pi.on("session_shutdown", () => {
		if (prototype[USER_MESSAGE_PATCH_SYMBOL] === state) {
			prototype.render = state!.originalRender as unknown;
			if (state!.originalInvalidate) prototype.invalidate = state!.originalInvalidate;
			else delete prototype.invalidate;
			delete prototype[USER_MESSAGE_PATCH_SYMBOL];
		}
		userMessageLayouts = new WeakMap();
		state!.activeCtx = undefined;
	});
}

interface AssistantMessagePatchState {
	activeCtx?: ExtensionContext;
	originalRender: (width: number) => string[];
	originalUpdateContent: (message: any) => void;
}

function alignAssistantContent(component: any): void {
	const children = component?.contentContainer?.children;
	if (!Array.isArray(children)) return;
	for (const child of children) {
		if (child instanceof Markdown || child instanceof Text) {
			child.paddingX = 0;
			child.invalidate?.();
		}
	}
}

export function installAssistantMessageRenderer(pi: ExtensionAPI, AssistantMessageComponent: any): void {
	const prototype = AssistantMessageComponent?.prototype as Record<PropertyKey, unknown> | undefined;
	if (!prototype || typeof prototype.render !== "function" || typeof prototype.updateContent !== "function") return;

	let state = prototype[ASSISTANT_MESSAGE_PATCH_SYMBOL] as AssistantMessagePatchState | undefined;
	if (!state) {
		state = {
			originalRender: prototype.render as (width: number) => string[],
			originalUpdateContent: prototype.updateContent as (message: any) => void,
		};
		prototype[ASSISTANT_MESSAGE_PATCH_SYMBOL] = state;
		prototype.render = function spacedAssistantRender(this: any, width: number): string[] {
			const rendered = state!.originalRender.call(this, width);
			if (!Array.isArray(rendered) || rendered.length === 0) return rendered;
			if (isThinkingOnlyAssistantMessage(this?.lastMessage)) return trimThinkingOnlyAssistantLines(rendered);
			if (this?.hasToolCalls) return rendered;
			const end = trimTrailingBlankLines(rendered);
			if (end.length === 0) return rendered;
			return [...end, ""];
		};
		prototype.updateContent = function alignedAssistantUpdateContent(this: any, message: any): void {
			state!.originalUpdateContent.call(this, message);
			const cwd = safeCtxCwd(state?.activeCtx);
			if (settingBoolean("alignAssistantMessages", true, cwd)) alignAssistantContent(this);
		};
	}

	pi.on("session_start", (_event: any, ctx: ExtensionContext) => {
		state!.activeCtx = ctx;
	});
	pi.on("session_shutdown", () => {
		if (prototype[ASSISTANT_MESSAGE_PATCH_SYMBOL] === state) {
			prototype.render = state!.originalRender as unknown;
			prototype.updateContent = state!.originalUpdateContent as unknown;
			delete prototype[ASSISTANT_MESSAGE_PATCH_SYMBOL];
		}
		state!.activeCtx = undefined;
	});
}

interface CompactionSummaryPatchState {
	activeCtx?: ExtensionContext;
	originalUpdateDisplay: () => void;
}

export function installCompactionSummaryRenderer(pi: ExtensionAPI, Component: any): void {
	const prototype = Component?.prototype as Record<PropertyKey, unknown> | undefined;
	if (!prototype || typeof prototype.updateDisplay !== "function") return;

	let state = prototype[COMPACTION_SUMMARY_RENDERER_PATCH_SYMBOL] as CompactionSummaryPatchState | undefined;
	if (!state) {
		state = {
			originalUpdateDisplay: prototype.updateDisplay as () => void,
		};
		prototype[COMPACTION_SUMMARY_RENDERER_PATCH_SYMBOL] = state;
		prototype.updateDisplay = function compactCompactionSummaryDisplay(this: any): void {
			const ctx = state?.activeCtx;
			const cwd = safeCtxCwd(ctx);
			if (!settingBoolean("compactCompactionMessages", true, cwd)) {
				state!.originalUpdateDisplay.call(this);
				return;
			}

			const theme = safeCtxTheme(ctx);
			const message = this?.message ?? {};
			const tokensBefore = Number.isFinite(Number(message.tokensBefore)) ? Number(message.tokensBefore) : 0;
			const tokenStr = tokensBefore.toLocaleString();
			const expanded = Boolean(this?.expanded);
			const summary = typeof message.summary === "string" && message.summary.trim() ? message.summary.trim() : "No summary was recorded.";

			this.paddingX = 0;
			this.paddingY = 0;
			this.setBgFn?.(undefined);
			this.clear?.();

			const hint = expanded ? "" : theme.fg("dim", " · ctrl+o to expand");
			this.addChild?.(makeTruncatedLines(`${stackPrefix(theme)}${toolLabel(theme, "Compacted ")}${theme.fg("success", `${tokenStr} tokens`)}${hint}`));

			if (expanded) {
				this.addChild?.(makeTruncatedLines(`${treeConnector(theme, "└", cwd)}${theme.fg("muted", "Summary")}`));
				this.addChild?.(new Markdown(summary, 0, 0, this?.markdownTheme ?? getMarkdownTheme(), {
					color: (text: string) => theme.fg("customMessageText", text),
				}));
			}
		};
	}

	pi.on("session_start", (_event: any, ctx: ExtensionContext) => {
		state!.activeCtx = ctx;
	});
	pi.on("session_shutdown", () => {
		if (prototype[COMPACTION_SUMMARY_RENDERER_PATCH_SYMBOL] === state) {
			prototype.updateDisplay = state!.originalUpdateDisplay as unknown;
			delete prototype[COMPACTION_SUMMARY_RENDERER_PATCH_SYMBOL];
		}
		state!.activeCtx = undefined;
	});
}

interface SkillInvocationPatchState {
	activeCtx?: ExtensionContext;
	originalUpdateDisplay: () => void;
}

interface CustomMessageSpacingPatchState {
	originalRender: (width: number) => string[];
}

export function installCustomMessageSpacingPatch(pi: ExtensionAPI, CustomMessageComponent: any): void {
	const prototype = CustomMessageComponent?.prototype as Record<PropertyKey, unknown> | undefined;
	if (!prototype || typeof prototype.render !== "function") return;

	let state = prototype[CUSTOM_MESSAGE_SPACING_PATCH_SYMBOL] as CustomMessageSpacingPatchState | undefined;
	if (!state) {
		state = { originalRender: prototype.render as (width: number) => string[] };
		prototype[CUSTOM_MESSAGE_SPACING_PATCH_SYMBOL] = state;
		prototype.render = function compactRuledCustomMessageRender(this: any, width: number): string[] {
			const rendered = state!.originalRender.call(this, width);
			if (!Array.isArray(rendered) || rendered.length === 0) return rendered;
			return trimOuterBlankLinesAroundRules(rendered);
		};
	}

	pi.on("session_shutdown", () => {
		if (prototype[CUSTOM_MESSAGE_SPACING_PATCH_SYMBOL] === state) {
			prototype.render = state!.originalRender as unknown;
			delete prototype[CUSTOM_MESSAGE_SPACING_PATCH_SYMBOL];
		}
	});
}

export function installSkillInvocationRenderer(pi: ExtensionAPI, Component: any): void {
	const prototype = Component?.prototype as Record<PropertyKey, unknown> | undefined;
	if (!prototype || typeof prototype.updateDisplay !== "function") return;

	let state = prototype[SKILL_INVOCATION_RENDERER_PATCH_SYMBOL] as SkillInvocationPatchState | undefined;
	if (!state) {
		state = {
			originalUpdateDisplay: prototype.updateDisplay as () => void,
		};
		prototype[SKILL_INVOCATION_RENDERER_PATCH_SYMBOL] = state;
		prototype.updateDisplay = function compactSkillInvocationDisplay(this: any): void {
			const ctx = state?.activeCtx;
			const cwd = safeCtxCwd(ctx);
			if (!settingBoolean("compactSkillMessages", true, cwd)) {
				state!.originalUpdateDisplay.call(this);
				return;
			}

			const th = safeCtxTheme(ctx);
			const skillBlock = this?.skillBlock ?? {};
			const name = typeof skillBlock.name === "string" && skillBlock.name.trim() ? skillBlock.name.trim() : "skill";
			const content = typeof skillBlock.content === "string" ? skillBlock.content : "";
			const expanded = Boolean(this?.expanded);

			this.paddingX = 0;
			this.paddingY = 0;
			this.setBgFn?.(undefined);
			this.clear?.();

			const hint = expanded ? "" : th.fg("dim", ` · ${keyText("app.tools.expand")} expand`);
			this.addChild?.(makeTruncatedLines(`${stackPrefix(th)}${toolLabel(th, "Skill ")}${th.fg("accent", name)}${hint}`));

			if (expanded) {
				this.addChild?.(makeTruncatedLines(`${treeConnector(th, "└", cwd)}${th.fg("muted", "Content")}`));
				this.addChild?.(new Markdown(`**${name}**\n\n${content}`, 0, 0, this?.markdownTheme ?? getMarkdownTheme(), {
					color: (text: string) => th.fg("customMessageText", text),
				}));
			}
		};
	}

	pi.on("session_start", (_event: any, ctx: ExtensionContext) => {
		state!.activeCtx = ctx;
	});
	pi.on("session_shutdown", () => {
		if (prototype[SKILL_INVOCATION_RENDERER_PATCH_SYMBOL] === state) {
			prototype.updateDisplay = state!.originalUpdateDisplay as unknown;
			delete prototype[SKILL_INVOCATION_RENDERER_PATCH_SYMBOL];
		}
		state!.activeCtx = undefined;
	});
}

interface MarkdownCodeBlockPatchState {
	activeCtx?: ExtensionContext;
	originalRenderToken: (token: any, width: number, nextTokenType?: string, styleContext?: unknown) => string[];
}

function codeBlockBgParts(ctx?: ExtensionContext): { open: string; close: string } {
	const marker = "\uE000";
	try {
		const theme = safeCtxHasUI(ctx) ? safeCtxTheme(ctx) : undefined;
		if (theme?.bg) return ansiPartsFromStyled(theme.bg("customMessageBg", marker));
	} catch {
		// Fall through to a neutral dark background.
	}
	return { open: "\x1b[48;5;236m", close: "\x1b[49m" };
}

function applyCodeBlockBg(line: string, ctx?: ExtensionContext): string {
	const { open, close } = codeBlockBgParts(ctx);
	if (!open) return line;
	const reapplied = line.replace(/\x1b\[(?:0|49)m/g, (reset) => `${reset}${open}`);
	return `${open}${reapplied}${close}`;
}

function padAnsiLine(line: string, width: number): string {
	return `${line}${" ".repeat(Math.max(0, width - visibleWidth(line)))}`;
}

function renderStyledCodeBlock(token: any, width: number, markdownTheme: any, ctx?: ExtensionContext): string[] {
	const contentWidth = stableRenderWidth(width, safeCtxCwd(ctx));
	const rawLang = typeof token?.lang === "string" ? token.lang.trim() : "";
	const lang = rawLang.split(/\s+/)[0] || undefined;
	const code = typeof token?.text === "string" ? token.text : "";

	if (contentWidth < 8) {
		return code.split("\n").map((line) => (markdownTheme?.codeBlock ? markdownTheme.codeBlock(line) : line));
	}

	let highlightedLines: string[];
	try {
		highlightedLines = markdownTheme?.highlightCode ? markdownTheme.highlightCode(code, lang) : code.split("\n").map((line: string) => (markdownTheme?.codeBlock ? markdownTheme.codeBlock(line) : line));
	} catch {
		highlightedLines = code.split("\n").map((line: string) => (markdownTheme?.codeBlock ? markdownTheme.codeBlock(line) : line));
	}

	const codeWidth = Math.max(1, contentWidth);
	const lines: string[] = [];
	for (const highlightedLine of highlightedLines) {
		const wrapped = wrapTextWithAnsi(highlightedLine, codeWidth);
		const segments = wrapped.length > 0 ? wrapped : [""];
		for (const segment of segments) {
			lines.push(applyCodeBlockBg(padAnsiLine(segment, codeWidth), ctx));
		}
	}
	return lines;
}

export function installMarkdownCodeBlockRenderer(pi: ExtensionAPI): void {
	const prototype = Markdown?.prototype as Record<PropertyKey, unknown> | undefined;
	if (!prototype || typeof prototype.renderToken !== "function") return;

	let state = prototype[MARKDOWN_CODE_BLOCK_PATCH_SYMBOL] as MarkdownCodeBlockPatchState | undefined;
	if (!state) {
		state = {
			originalRenderToken: prototype.renderToken as MarkdownCodeBlockPatchState["originalRenderToken"],
		};
		prototype[MARKDOWN_CODE_BLOCK_PATCH_SYMBOL] = state;
		prototype.renderToken = function styledCodeBlockRenderToken(this: any, token: any, width: number, nextTokenType?: string, styleContext?: unknown): string[] {
			const ctx = state?.activeCtx;
			const cwd = safeCtxCwd(ctx);
			if (token?.type === "code" && settingBoolean("styledCodeBlocks", true, cwd)) {
				const codeLines = renderStyledCodeBlock(token, width, this?.theme, ctx);
				if (nextTokenType && nextTokenType !== "space") return [...codeLines, ""];
				return codeLines;
			}
			return state!.originalRenderToken.call(this, token, width, nextTokenType, styleContext);
		};
	}

	pi.on("session_start", (_event: any, ctx: ExtensionContext) => {
		state!.activeCtx = ctx;
	});
	pi.on("session_shutdown", () => {
		if (prototype[MARKDOWN_CODE_BLOCK_PATCH_SYMBOL] === state) {
			prototype.renderToken = state!.originalRenderToken as unknown;
			delete prototype[MARKDOWN_CODE_BLOCK_PATCH_SYMBOL];
		}
		state!.activeCtx = undefined;
	});
}
