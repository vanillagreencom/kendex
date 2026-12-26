import type { ExtensionAPI, ExtensionContext, MessageEndEvent, ToolRenderers } from "@earendil-works/pi-coding-agent";
import { lstat, realpath, stat } from "node:fs/promises";
import { dirname, join, relative } from "node:path";

import {
	attachDiffDetails,
	attachPatchDetails,
	buildStructuredDiff,
	configuredDiffRowLimit,
	diffSummary,
	editOperationsFromArgs,
	expectedEditHash,
	fileHash,
	hasLineChanges,
	MAX_DIFF_INPUT_BYTES,
	mutationPath,
	readDiffBytes,
	readDiffSnapshot,
	renderBashDiffOutput,
	renderMutationCallPreview,
	renderStructuredDiff,
	shouldRenderBashDiffsForCommand,
	suppressReadOnlyBashDiffOutput,
	textSnapshot,
	wholeFileDiff,
	type DiffSnapshot,
	type StructuredDiff,
} from "./diff.js";
import { renderReadImages } from "./images.js";
import {
	bashLiveOutputDelayMs,
	bashLiveTailLines,
	bashOutputMode,
	diffExpandedContext,
	readOutputMode,
	searchOutputMode,
	settingNumber,
	stackToolCalls,
} from "./settings.js";
import { stackPrefix, toolLabel, treeConnector } from "./theme.js";
import {
	bashCallText,
	clearBlink,
	commandExit,
	componentHasVisibleLines,
	holdUntilFinalRender,
	lineCount,
	makeEmpty,
	makeTruncatedLines,
	preview,
	readCallText,
	imageUnsupportedLine,
	imageUnsupportedModel,
	readOnlyCallText,
	readResultSummary,
	renderPathListPreview,
	renderToolPathText,
	renderPendingCall,
	renderPendingDetail,
	resultTruncated,
	splitTerminalLines,
	textContent,
} from "./text.js";
import { renderStackedToolResult, STACK_MAX_ITEMS } from "./stack.js";

export function contextCwd(context: any, fallback: string): string {
	return context?.cwd ?? fallback;
}

type MutationTarget = { path: string; key: string };
type PendingMutation =
	| { kind: "running"; path: string; snapshot?: DiffSnapshot; whole?: { target?: MutationTarget; shared: boolean } }
	| { kind: "awaitingTranscript"; invalidate?: () => void };

async function mutationTarget(path: string, cwd: string, kind: string): Promise<MutationTarget | undefined> {
	const target = mutationPath(path, cwd);
	if (!target) return undefined;
	try {
		const { dev, ino } = await stat(target, { bigint: true });
		return { path: target, key: `file:${dev}:${ino}` };
	} catch (error) {
		// Edit can try other spellings of an absent target. Only write can use
		// the absent path as evidence of where it will create a file.
		if (kind !== "write" || (error as NodeJS.ErrnoException).code !== "ENOENT") return undefined;
	}
	let ancestor = target;
	for (;;) {
		try {
			await lstat(ancestor);
			break;
		} catch (error) {
			const parent = dirname(ancestor);
			if (parent === ancestor || (error as NodeJS.ErrnoException).code !== "ENOENT") return undefined;
			ancestor = parent;
		}
	}
	// A dangling symlink is an entry, so stop there if realpath cannot resolve it.
	if (ancestor === target) return undefined;
	const directory = await realpath(ancestor).catch(() => undefined);
	if (!directory) return undefined;
	const spelling = join(directory, relative(ancestor, target));
	return { path: target, key: process.platform === "win32" ? spelling.toLowerCase() : spelling };
}

/** Pi awaits tool_call before execution. Keep old bytes only while the call
 *  runs, and keep each expanded file inside this session's display window. */
export function registerMutationDiffEvents(pi: ExtensionAPI): WholeFileWindow {
	const pending = new Map<string, PendingMutation>();
	const window: WholeFileWindow = { rows: [], expanded: new Map(), pending };
	let knownFileBatch = false;
	const withFingerprint = (id: string, details: object | undefined, hash: string) => {
		pending.set(id, { kind: "awaitingTranscript" });
		return { details: { ...details, kendexFileHash: hash } };
	};
	pi.on("tool_call", async (event, ctx) => {
		const { toolName } = event;
		if (!ctx.hasUI || !MUTATION_TOOLS.has(toolName)) return;
		const fileMode = knownFileBatch && diffExpandedContext(ctx.cwd) === "file";
		if (toolName === "edit" && !fileMode) return;
		const input = event.input as Record<string, unknown>;
		const path = input.path ?? input.file_path;
		if (typeof path !== "string" || (toolName === "write" && typeof input.content !== "string")) return;
		if (pending.size >= STACK_MAX_ITEMS) {
			for (const other of pending.values()) if (other.kind === "running" && other.whole) other.whole.shared = true;
			return;
		}
		const record: Extract<PendingMutation, { kind: "running" }> = { kind: "running", path, whole: fileMode ? { shared: false } : undefined };
		pending.set(event.toolCallId, record);
		if (record.whole) {
			const target = await mutationTarget(path, ctx.cwd, toolName);
			if (pending.get(event.toolCallId) !== record) return;
			record.whole.target = target;
			// Pi preflights parallel calls before any native edit enters its file queue.
			// A sibling reaching the same file can make either saved pre-image stale.
			for (const other of pending.values()) {
				if (other === record || other.kind !== "running") continue;
				const sibling = other.whole?.target;
				if (target && sibling && target.path !== sibling.path && target.key !== sibling.key) continue;
				record.whole.shared = true;
				if (other.whole) other.whole.shared = true;
			}
		}
		if (toolName === "edit" && (!record.whole?.target || event.parentToolCallId)) return;
		const snapshot = await readDiffSnapshot(path, ctx.cwd);
		// A lifecycle reset during the read must not restore an old call's state.
		if (pending.get(event.toolCallId) === record) record.snapshot = snapshot;
	});
	pi.on("tool_result", (event, ctx) => {
		const record = pending.get(event.toolCallId);
		pending.delete(event.toolCallId);
		const { toolName, input } = event;
		if (!ctx.hasUI || !MUTATION_TOOLS.has(toolName) || event.isError) return;
		if (event.details !== undefined && (event.details === null || typeof event.details !== "object" || Array.isArray(event.details))) return;
		const path = input.path ?? input.file_path;
		// A later handler can change arguments. Never diff a different target's old bytes.
		if (record?.kind !== "running" || !record.snapshot || path !== record.path) return;
		const whole = record.whole?.target && !record.whole.shared && !event.parentToolCallId && diffExpandedContext(ctx.cwd) === "file";
		if (toolName === "edit") {
			if (!whole || record.snapshot.kind !== "text") return;
			const details = event.details as { patch?: unknown } | undefined;
			const hash = expectedEditHash(record.snapshot.text, details?.patch);
			if (hash) return withFingerprint(event.toolCallId, details, hash);
			return;
		}
		if (typeof input.content !== "string") return;
		const after = textSnapshot(input.content);
		const result = attachDiffDetails({ details: event.details }, record.snapshot, after, record.path);
		const diff = result.details?.kendexDiff as StructuredDiff | undefined;
		if (whole && after.kind === "text" && diff && hasLineChanges(diff)) {
			return withFingerprint(event.toolCallId, result.details, fileHash(after.text));
		}
		return { details: result.details };
	});
	pi.on("tool_execution_end", (event) => {
		if (pending.get(event.toolCallId)?.kind === "running") pending.delete(event.toolCallId);
	});
	pi.on("message_end", ({ message }, ctx) => {
		if (!ctx.hasUI) return;
		// Pi delivers the final assistant message before preflighting any call.
		if (message.role === "assistant") {
			knownFileBatch = message.content.every((block) => block.type !== "toolCall" || WHOLE_FILE_BATCH_TOOLS.has(block.name));
			return;
		}
		// Native result messages arrive in transcript order even after parallel execution.
		if (message.role !== "toolResult") return;
		const id = mutationResultId(message);
		if (id !== undefined) updateWholeFileWindow(window, [...window.rows, id].slice(-WHOLE_FILE_MAX_ROWS));
		const record = pending.get(message.toolCallId);
		if (record?.kind !== "awaitingTranscript") return;
		pending.delete(message.toolCallId);
		invalidateMutationRow(record.invalidate);
	});
	const clear = () => {
		knownFileBatch = false;
		pending.clear();
	};
	pi.on("agent_end", clear);
	const load = (_event: unknown, ctx: ExtensionContext) => {
		clear();
		updateWholeFileWindow(window, []);
		if (ctx.hasUI) window.rows = branchMutationRows(ctx);
	};
	pi.on("session_start", load);
	pi.on("session_tree", load);
	pi.on("session_shutdown", () => {
		clear();
		updateWholeFileWindow(window, []);
	});
	return window;
}

interface BashLiveTailState {
	startedAt?: number;
	tailShown?: boolean;
	timer?: ReturnType<typeof setTimeout>;
}

function bashLiveTailState(context: any): BashLiveTailState {
	const state = context?.state;
	if (!state || typeof state !== "object") return {};
	const record = state as Record<string, unknown>;
	if (!record.kendexBashLiveTail || typeof record.kendexBashLiveTail !== "object") record.kendexBashLiveTail = {};
	return record.kendexBashLiveTail as BashLiveTailState;
}

function markBashStarted(context: any): BashLiveTailState {
	const state = bashLiveTailState(context);
	if (!state.startedAt && context?.executionStarted) state.startedAt = Date.now();
	return state;
}

function clearBashLiveTailTimer(state: BashLiveTailState): void {
	if (!state.timer) return;
	clearTimeout(state.timer);
	state.timer = undefined;
}

function scheduleBashLiveTailRerender(state: BashLiveTailState, context: any, delayMs: number): void {
	if (state.tailShown || state.timer || typeof context?.invalidate !== "function") return;
	const startedAt = state.startedAt ?? Date.now();
	const remaining = Math.max(0, startedAt + delayMs - Date.now());
	state.timer = setTimeout(() => {
		state.timer = undefined;
		try {
			context.invalidate();
		} catch {
			// Best-effort redraw only; tool execution continues either way.
		}
	}, remaining);
	state.timer.unref?.();
}

function renderBashTail(output: string, limit: number, theme: any, cwd?: string): string {
	const trimmed = output.replace(/(?:\r?\n)+$/, "");
	if (!trimmed) return "";
	const tailLines = splitTerminalLines(preview(trimmed, limit, "tail", cwd));
	return tailLines.map((line) => theme.fg("dim", line)).join("\n");
}

function diffSkippedNote(reason: string, theme: any): string {
	return theme.fg("warning", ` · diff skipped: ${reason}`);
}

interface WriteCallSnapshot {
	path: string;
	snapshot?: DiffSnapshot;
}

/** The written file as it stood before the call, read once per path into the
 *  row's renderer state off the render path; undefined until the read settles,
 *  which redraws the row. The row drops it at its final render or when the
 *  agent run ends without one, so a session's rows hold no file text. */
function writeCallSnapshot(context: any, targetPath: string, cwd: string): DiffSnapshot | undefined {
	const state = context?.state;
	if (!state || typeof state !== "object") return undefined;
	const record = state as Record<string, unknown>;
	if (context.executionStarted && !context.isPartial) {
		delete record.kendexWriteSnapshot;
		return undefined;
	}
	const current = record.kendexWriteSnapshot as WriteCallSnapshot | undefined;
	if (current?.path === targetPath) return current.snapshot;
	const next: WriteCallSnapshot = { path: targetPath };
	const release = () => {
		if (record.kendexWriteSnapshot === next) delete record.kendexWriteSnapshot;
	};
	if (!holdUntilFinalRender(context, release)) return undefined;
	record.kendexWriteSnapshot = next;
	void readDiffSnapshot(targetPath, cwd).then((snapshot) => {
		if (record.kendexWriteSnapshot !== next) return;
		next.snapshot = snapshot;
		try {
			context.invalidate?.();
		} catch {
			// Best-effort redraw only; the row draws the preview on its next render.
		}
	});
	return undefined;
}

const WHOLE_FILE_MAX_ROWS = 32;
const MUTATION_TOOLS = new Set(["edit", "write"]);
const WHOLE_FILE_BATCH_TOOLS = new Set([...MUTATION_TOOLS, "read", "grep", "find", "ls"]);
type FileCheck = { kind: "pending" } | { kind: "exact"; text: string } | { kind: "changed" } | { kind: "unreadable" } | { kind: "skipped"; reason: string };
type ExpandedFile = { path: string; hash: string; check: FileCheck; invalidate: () => void };
type WholeFileWindow = { rows: string[]; expanded: Map<string, ExpandedFile>; pending: Map<string, PendingMutation> };

function invalidateMutationRow(invalidate?: () => void): void {
	try {
		invalidate?.();
	} catch {
		// Pi may have dropped the component during a session transition.
	}
}

function updateWholeFileWindow(window: WholeFileWindow, rows: string[]): void {
	window.rows = rows;
	for (const [id, entry] of window.expanded) {
		if (rows.includes(id)) continue;
		window.expanded.delete(id);
		// Pi's renderer context invalidates the component and replaces its final
		// result component, so historical rows drop their rendered whole files too.
		invalidateMutationRow(entry.invalidate);
	}
}

function mutationResultId(message: MessageEndEvent["message"]): string | undefined {
	if (message.role === "toolResult" && !message.isError && MUTATION_TOOLS.has(message.toolName)) return message.toolCallId;
	return undefined;
}

function branchMutationRows(ctx: ExtensionContext): string[] {
	const branch = ctx.sessionManager.getBranch();
	const rows: string[] = [];
	for (let index = branch.length - 1; index >= 0 && rows.length < WHOLE_FILE_MAX_ROWS; index--) {
		const entry = branch[index];
		if (entry?.type !== "message") continue;
		const id = mutationResultId(entry.message);
		if (id !== undefined) rows.push(id);
	}
	return rows.reverse();
}

function checkedFile(window: WholeFileWindow, context: MutationContext, path: string, hash: string): FileCheck {
	const id = context.toolCallId;
	const current = window.expanded.get(id);
	if (current?.path === path && current.hash === hash) {
		current.invalidate = context.invalidate;
		return current.check;
	}
	const next: ExpandedFile = { path, hash, check: { kind: "pending" }, invalidate: context.invalidate };
	window.expanded.set(id, next);
	void readDiffBytes(path).then((snapshot) => {
		if (window.expanded.get(id) !== next) return;
		next.check = snapshot.kind === "skipped" || snapshot.kind === "unreadable"
			? snapshot
			: snapshot.kind === "bytes" && fileHash(snapshot.bytes) === hash ? { kind: "exact", text: snapshot.bytes.toString("utf8") } : { kind: "changed" };
		invalidateMutationRow(next.invalidate);
	});
	return next.check;
}

type MutationRenderer = NonNullable<ToolRenderers["renderResult"]>;
type MutationContext = Pick<Parameters<MutationRenderer>[3], "toolCallId" | "invalidate">;
type MutationTheme = Parameters<MutationRenderer>[2];

function mutationRowDiff(kind: "edit" | "write", hash: unknown, structured: StructuredDiff, expanded: boolean, theme: MutationTheme, context: MutationContext | undefined, targetPath: string, cwd: string, window?: WholeFileWindow): { diff: StructuredDiff; note: string } {
	const compact = { diff: structured, note: "" };
	if (!window || !context) return compact;
	if (!expanded || !hasLineChanges(structured) || diffExpandedContext(cwd) !== "file") {
		window.expanded.delete(context.toolCallId);
		const record = window.pending.get(context.toolCallId);
		if (record?.kind === "awaitingTranscript") record.invalidate = undefined;
		return compact;
	}
	const hunks = (reason: string) => ({ diff: structured, note: theme.fg("dim", ` · whole file: ${reason}`) });
	const pending = window.pending.get(context.toolCallId);
	if (pending?.kind === "awaitingTranscript") {
		pending.invalidate = context.invalidate;
		return compact;
	}
	if (!window.rows.includes(context.toolCallId)) return hunks(`newest ${WHOLE_FILE_MAX_ROWS} rows only`);
	const path = mutationPath(targetPath, cwd);
	if (!path || typeof hash !== "string") return hunks("could not verify this result");
	const check = checkedFile(window, context, path, hash);
	switch (check.kind) {
		case "pending": return compact;
		case "skipped": return hunks(check.reason);
		case "unreadable": return hunks("could not read the file");
		case "exact": {
			const text = kind === "edit" ? check.text.replace(/^\uFEFF/, "") : check.text;
			const limit = configuredDiffRowLimit(true, cwd);
			const diff = wholeFileDiff(structured, text, limit);
			if (diff === "over-limit") return hunks(`over ${limit} diff lines`);
			if (!diff) return hunks("does not match this diff");
			return { diff, note: theme.fg("dim", " · whole file") };
		}
		case "changed": return hunks(`changed since this ${kind}`);
	}
}

export function createReadRenderers(cwd: string): ToolRenderers {
	return {
		renderShell: "self",
		renderCall(args: any, theme: any, context: any) {
			return renderPendingCall(readCallText(args ?? {}, theme, context?.cwd ?? cwd), theme, context, cwd);
		},
		renderResult(result: any, { expanded, isPartial }: any, theme: any, context: any) {
			const stacked = stackToolCalls(context?.cwd ?? cwd);
			if (stacked) return renderStackedToolResult("read", result, isPartial, expanded, theme, context, cwd);
			const call = readCallText(context?.args ?? {}, theme, context?.cwd ?? cwd);
			if (isPartial) return renderPendingDetail("reading…", theme);
			clearBlink(context);
			const content = textContent(result);
			const count = lineCount(content);
			const summary = readResultSummary(result, context?.args ?? {}, theme);
			const mode = readOutputMode(context?.cwd ?? cwd);
			const imageWarning = imageUnsupportedLine(imageUnsupportedModel(result?.details), theme, treeConnector(theme, "└", context?.cwd ?? cwd));
			if (mode === "hidden") {
				const row = imageWarning ? makeTruncatedLines(`${stackPrefix(theme)}${call}${imageWarning}`) : makeEmpty();
				return renderReadImages(row, result, expanded, theme, context, cwd);
			}
			let text = `${stackPrefix(theme)}${call}${theme.fg("dim", " · ")}${summary}`;
			if (mode === "preview" && expanded && content) {
				const limit = Math.max(1, Math.floor(settingNumber("readPreviewLines", 80, context?.cwd)));
				text += `\n${splitTerminalLines(preview(content, limit, "head", context?.cwd))
					.map((line) => `${treeConnector(theme, "│")}${theme.fg("dim", line)}`)
					.join("\n")}`;
				if (count > limit) text += `\n${treeConnector(theme, "│")}${theme.fg("muted", `… ${count - limit} more line(s)`)}`;
			}
			text += imageWarning;
			return renderReadImages(makeTruncatedLines(text), result, expanded, theme, context, cwd);
		},
	};
}

export function createBashRenderers(cwd: string): ToolRenderers {
	return {
		renderShell: "self",
		renderCall(args: any, theme: any, context: any) {
			markBashStarted(context);
			return renderPendingCall(bashCallText(args ?? {}, theme, context?.expanded ?? false, context?.cwd ?? cwd), theme, context, cwd);
		},
		renderResult(result: any, { expanded, isPartial }: any, theme: any, context: any) {
			const stacked = stackToolCalls(context?.cwd ?? cwd);
			if (stacked) return renderStackedToolResult("bash", result, isPartial, expanded, theme, context, cwd);
			const effectiveCwd = context?.cwd ?? cwd;
			const call = bashCallText(context?.args ?? {}, theme, expanded, effectiveCwd);
			const output = textContent(result);
			const liveTailState = markBashStarted(context);
			if (isPartial) {
				const trimmedOutput = output.trim();
				const partialMode = bashOutputMode(effectiveCwd);
				if (partialMode !== "summary" && partialMode !== "hidden" && trimmedOutput) {
					const delayMs = bashLiveOutputDelayMs(effectiveCwd);
					const startedAt = liveTailState.startedAt ?? Date.now();
					if (Date.now() - startedAt >= delayMs) {
						clearBashLiveTailTimer(liveTailState);
						liveTailState.tailShown = true;
						const tailText = renderBashTail(output, bashLiveTailLines(effectiveCwd), theme, effectiveCwd);
						if (tailText) return makeTruncatedLines(tailText);
					}
					scheduleBashLiveTailRerender(liveTailState, context, delayMs);
				}
				return makeEmpty();
			}
			clearBlink(context);
			clearBashLiveTailTimer(liveTailState);
			const failed = Boolean(context?.isError || result?.isError);
			const exit = failed ? commandExit(output) : 0;
			const count = lineCount(output);
			const exitLabel = exit === null ? "failed" : `exit ${exit}`;
			let summary = theme.fg(failed ? "error" : "success", exitLabel);
			summary += theme.fg("dim", ` · ${count} line${count === 1 ? "" : "s"}`);
			if (resultTruncated(result)) summary += theme.fg("warning", " · truncated");
			const mode = bashOutputMode(effectiveCwd);
			if (mode === "hidden") return makeEmpty();
			let text = `${stackPrefix(theme)}${call}${theme.fg("dim", " · ")}${summary}`;
			const renderDiffs = shouldRenderBashDiffsForCommand(context?.args ?? {}, effectiveCwd);
			const suppressDiffOutput = output ? suppressReadOnlyBashDiffOutput(context?.args ?? {}, output, effectiveCwd) : false;
			const diffPreview = output && mode !== "summary" ? renderBashDiffOutput(output, theme, expanded, effectiveCwd, renderDiffs) : null;
			if (diffPreview) {
				text += `\n${diffPreview}`;
			} else if (!suppressDiffOutput && mode === "preview" && output) {
				const limit = Math.max(1, Math.floor(settingNumber(expanded ? "bashPreviewLines" : "bashCollapsedLines", expanded ? 80 : 10, effectiveCwd)));
				text += `\n${splitTerminalLines(preview(output, limit, "tail", effectiveCwd))
					.map((line) => theme.fg("dim", line))
					.join("\n")}`;
				if (count > limit) text += `\n${theme.fg("muted", `… ${count - limit} older line(s)`)}`;
			} else if (!suppressDiffOutput && mode === "opencode" && expanded && output) {
				const limit = Math.max(1, Math.floor(settingNumber("bashPreviewLines", 80, effectiveCwd)));
				text += `\n${splitTerminalLines(preview(output, limit, "tail", effectiveCwd))
					.map((line) => theme.fg("dim", line))
					.join("\n")}`;
				if (count > limit) text += `\n${theme.fg("muted", `… ${count - limit} older line(s)`)}`;
			} else if (!suppressDiffOutput && mode === "opencode" && liveTailState.tailShown && output) {
				const tailText = renderBashTail(output, bashLiveTailLines(effectiveCwd), theme, effectiveCwd);
				if (tailText) text += `\n${tailText}`;
			}
			return makeTruncatedLines(text);
		},
	};
}

export function createEditRenderers(cwd: string, window?: WholeFileWindow): ToolRenderers {
	return {
		renderShell: "self",
		renderCall(args: any, theme: any, context: any) {
			const effectiveCwd = context?.cwd ?? cwd;
			const targetPath = args?.path ?? args?.file_path ?? "";
			if (context?.argsComplete) {
				const diffs = editOperationsFromArgs(args).map((edit) => ({ ...buildStructuredDiff(edit.oldText, edit.newText), path: targetPath }));
				const previewComponent = renderMutationCallPreview("Edit", String(targetPath), diffs, theme, context, effectiveCwd);
				if (componentHasVisibleLines(previewComponent)) return previewComponent;
			}
			return renderPendingCall(`${toolLabel(theme, "Edit ")}${renderToolPathText(targetPath, theme, effectiveCwd)}`, theme, context, cwd);
		},
		renderResult(result: any, { expanded, isPartial }: any, theme: any, context: any) {
			const args = context?.args ?? {};
			const targetPath = args.path ?? args.file_path ?? "";
			const call = `${toolLabel(theme, "Edit ")}${renderToolPathText(targetPath, theme, context?.cwd ?? cwd)}`;
			if (isPartial) return renderPendingDetail("editing…", theme);
			result = attachPatchDetails({ ...result }, targetPath);
			clearBlink(context);
			const structured = result?.details?.kendexDiff as StructuredDiff | undefined;
			if (context?.isError || result?.isError) {
				const errorText = splitTerminalLines(textContent(result))[0] || "edit failed";
				return makeTruncatedLines(`${stackPrefix(theme)}${call}${theme.fg("dim", " · ")}${theme.fg("error", errorText)}`);
			}
			const skipped = result?.details?.kendexDiffSkipped;
			const summary = structured ? diffSummary(structured, theme, context?.cwd ?? cwd) : theme.fg("success", "applied") + (typeof skipped === "string" ? diffSkippedNote(skipped, theme) : "");
			let text = `${stackPrefix(theme)}${call}${theme.fg("dim", " · ")}${summary}`;
			if (structured) {
				const { diff, note } = mutationRowDiff("edit", result?.details?.kendexFileHash, structured, expanded, theme, context, String(targetPath), context?.cwd ?? cwd, window);
				text += `${note}\n${renderStructuredDiff(diff, theme, expanded, context?.cwd ?? cwd, undefined, targetPath, 0, structured)}`;
			}
			return makeTruncatedLines(text);
		},
	};
}

export function createWriteRenderers(cwd: string, window?: WholeFileWindow): ToolRenderers {
	return {
		renderShell: "self",
		renderCall(args: any, theme: any, context: any) {
			const effectiveCwd = context?.cwd ?? cwd;
			const targetPath = args?.path ?? args?.file_path ?? "";
			const lineTotal = lineCount(args?.content ?? "");
			let skipNote = "";
			if (context?.argsComplete && typeof args?.content === "string") {
				const before = writeCallSnapshot(context, String(targetPath), effectiveCwd);
				const after = textSnapshot(args.content);
				const skipped = before?.kind === "skipped" ? before : after.kind === "skipped" ? after : undefined;
				if (skipped) skipNote = diffSkippedNote(skipped.reason, theme);
				else if (before && after.kind === "text") {
					const label: "Write" | "Create" = before.kind === "absent" ? "Create" : "Write";
					const diff = { ...buildStructuredDiff(before.kind === "text" ? before.text : "", after.text), path: String(targetPath) };
					const previewComponent = renderMutationCallPreview(label, String(targetPath), [diff], theme, context, effectiveCwd);
					if (componentHasVisibleLines(previewComponent)) return previewComponent;
				}
			}
			return renderPendingCall(`${toolLabel(theme, "Write ")}${renderToolPathText(targetPath, theme, effectiveCwd)} ${theme.fg("dim", `· ${lineTotal} lines`)}${skipNote}`, theme, context, cwd);
		},
		renderResult(result: any, { expanded, isPartial }: any, theme: any, context: any) {
			const args = context?.args ?? {};
			const targetPath = args.path ?? args.file_path ?? "";
			const lineTotal = lineCount(args.content ?? "");
			const label = result?.details?.kendexDiffWasNewFile ? "Create " : "Write ";
			const call = `${toolLabel(theme, label)}${renderToolPathText(targetPath, theme, context?.cwd ?? cwd)} ${theme.fg("dim", `· ${lineTotal} lines`)}`;
			if (isPartial) return renderPendingDetail("writing…", theme);
			clearBlink(context);
			const structured = result?.details?.kendexDiff as StructuredDiff | undefined;
			if (context?.isError || result?.isError) {
				const errorText = splitTerminalLines(textContent(result))[0] || "write failed";
				return makeTruncatedLines(`${stackPrefix(theme)}${call}${theme.fg("dim", " · ")}${theme.fg("error", errorText)}`);
			}
			const skipped = result?.details?.kendexDiffSkipped;
			const summary = structured ? diffSummary(structured, theme, context?.cwd ?? cwd) : theme.fg("success", "written") + (typeof skipped === "string" ? diffSkippedNote(skipped, theme) : "");
			let text = `${stackPrefix(theme)}${call}${theme.fg("dim", " · ")}${summary}`;
			if (structured) {
				const { diff, note } = mutationRowDiff("write", result?.details?.kendexFileHash, structured, expanded, theme, context, String(targetPath), context?.cwd ?? cwd, window);
				text += `${note}\n${renderStructuredDiff(diff, theme, expanded, context?.cwd ?? cwd, undefined, targetPath, 0, structured)}`;
			}
			return makeTruncatedLines(text);
		},
	};
}

export function createReadOnlyRenderers(cwd: string, toolName: "grep" | "find" | "ls"): ToolRenderers {
	return {
		renderShell: "self",
		renderCall(args: any, theme: any, context: any) {
			return renderPendingCall(readOnlyCallText(toolName, args ?? {}, theme, context?.cwd ?? cwd), theme, context, cwd);
		},
		renderResult(result: any, { expanded, isPartial }: any, theme: any, context: any) {
			const stacked = stackToolCalls(context?.cwd ?? cwd);
			if (stacked) return renderStackedToolResult(toolName, result, isPartial, expanded, theme, context, cwd);
			const call = readOnlyCallText(toolName, context?.args ?? {}, theme, context?.cwd ?? cwd);
			if (isPartial) return renderPendingDetail(`${toolName}…`, theme);
			clearBlink(context);
			const output = textContent(result);
			const count = output.trim() ? lineCount(output) : 0;
			const label = toolName === "grep"
				? `${count} match${count === 1 ? "" : "es"}`
				: toolName === "ls"
					? `${count} entr${count === 1 ? "y" : "ies"}`
					: `${count} file${count === 1 ? "" : "s"}`;
			let summary = count === 0 ? theme.fg("muted", toolName === "grep" ? "no matches" : toolName === "ls" ? "empty" : "no files") : theme.fg("success", label);
			if (resultTruncated(result)) summary += theme.fg("warning", " · truncated");
			const mode = searchOutputMode(context?.cwd ?? cwd);
			if (mode === "hidden") return makeEmpty();
			let text = `${stackPrefix(theme)}${call}${theme.fg("dim", " · ")}${summary}`;
			if (mode === "preview" && expanded && output) {
				if (toolName === "find" || toolName === "ls") {
					text += `\n${renderPathListPreview(output, toolName, theme, expanded, context?.cwd)}`;
				} else {
					const limit = Math.max(1, Math.floor(settingNumber("searchPreviewLines", 80, context?.cwd)));
					text += `\n${splitTerminalLines(preview(output, limit, "head", context?.cwd))
						.map((line) => `${treeConnector(theme, "│")}${theme.fg("dim", line)}`)
						.join("\n")}`;
					if (count > limit) text += `\n${treeConnector(theme, "│")}${theme.fg("muted", `… ${count - limit} more result line(s)`)}`;
				}
			}
			return makeTruncatedLines(text);
		},
	};
}

