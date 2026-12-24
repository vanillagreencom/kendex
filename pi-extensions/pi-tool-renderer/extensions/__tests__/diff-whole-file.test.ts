import { afterEach, beforeEach, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { readFileSync, realpathSync, unlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { createFauxCore, fauxAssistantMessage, fauxText, fauxToolCall } from "@earendil-works/pi-ai";
import { join, relative } from "node:path";
import * as agent from "@earendil-works/pi-coding-agent";
import { stripAnsi } from "../tool-renderer/ansi.js";
import { attachDiffDetails, attachPatchDetails, buildStructuredDiff, textSnapshot, wholeFileDiff, type StructuredDiff } from "../tool-renderer/diff.js";
import { clearPackageConfigCache } from "../tool-renderer/package-config.js";
import { createEditRenderers, createWriteRenderers, registerWholeFileEvents, registerWriteDiffEvents } from "../tool-renderer/tools.js";
import { useWorld } from "./helpers/world.js";

const world = useWorld();
const previousColumns = process.env.COLUMNS;
afterEach(() => {
	if (previousColumns === undefined) delete process.env.COLUMNS;
	else process.env.COLUMNS = previousColumns;
});
const theme = { bg: (_token: string, text: string) => text, bold: (text: string) => text, fg: (_token: string, text: string) => text };
const file = (count: number, change: (index: number) => string | null = (index) => `line ${index}`) =>
	Array.from({ length: count }, (_, index) => change(index)).filter((line) => line !== null).join("\n") + "\n";
const before = file(40);
const edit = { oldText: "line 2\n", newText: "line 2 changed\n" };
const digest = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");
const after = file(40, (index) => index === 2 ? "line 2 changed" : index === 30 ? null : `line ${index}`) + "appended\n";

function sides(diff: StructuredDiff): { old: string[]; new: string[] } {
	return {
		old: diff.lines.filter((line) => line.type !== "add").map((line) => line.content),
		new: diff.lines.filter((line) => line.type !== "del").map((line) => line.content),
	};
}

function useFileContext(settings: Record<string, unknown> = {}): void {
	writeFileSync(join(world().cwd, ".pi", "settings.json"), JSON.stringify({ kendex: { extensionManager: { config: { "@vanillagreen/pi-tool-renderer": { diffExpandedContext: "file", ...settings } } } } }));
	clearPackageConfigCache();
}

const lines = (text: string) => text.split("\n").slice(0, -1);

test("a write diff becomes the whole file on both sides, with its line numbers", () => {
	const compact = buildStructuredDiff(before, after);
	expect(compact.lines.some((line) => line.type === "sep")).toBe(true);
	const whole = wholeFileDiff(compact, after)!;
	expect(whole.lines.some((line) => line.type === "sep")).toBe(false);
	expect(sides(whole)).toEqual({ old: lines(before), new: lines(after) });
	expect(whole.lines.filter((line) => line.type !== "del").map((line) => line.newNum)).toEqual(lines(after).map((_, index) => index + 1));
	expect(whole.lines.filter((line) => line.type !== "add").map((line) => line.oldNum)).toEqual(lines(before).map((_, index) => index + 1));
	expect({ additions: whole.additions, removals: whole.removals }).toEqual({ additions: compact.additions, removals: compact.removals });
});

test("Pi's edit patch becomes the whole file on both sides", async () => {
	const { cwd } = world();
	writeFileSync(join(cwd, "demo.txt"), before);
	const edits = [{ oldText: "line 2\n", newText: "line 2 changed\n" }, { oldText: "line 30\n", newText: "" }, { oldText: "line 39\n", newText: "line 39\nappended\n" }];
	const result = await agent.createEditTool(cwd).execute("call", { path: "demo.txt", edits });
	const diff = attachPatchDetails({ ...result }, "demo.txt").details.kendexDiff as StructuredDiff;
	expect(sides(wholeFileDiff(diff, after)!)).toEqual({ old: lines(before), new: lines(after) });
});

for (const [name, changed] of [
	["a line was inserted above the change", `inserted\n${after}`],
	["the file was cut short", file(10)],
	["the changed line was edited again", after.replace("line 2 changed", "line 2 changed twice")],
] as const) {
	test(`no whole file when ${name}`, () => {
		expect(wholeFileDiff(buildStructuredDiff(before, after), changed)).toBeNull();
	});
}

type Handler = (event: any, ctx: any) => unknown;

/** Pi's event surface for registerWholeFileEvents, over a session branch the case controls. */
function host() {
	const handlers = new Map<string, Handler[]>();
	const branch: any[] = [];
	const api = { on: (event: string, handler: Handler) => handlers.set(event, [...(handlers.get(event) ?? []), handler]) } as unknown as agent.ExtensionAPI;
	registerWriteDiffEvents(api);
	registerWholeFileEvents(api);
	const ctx = () => ({ cwd: world().cwd, hasUI: true, sessionManager: { getBranch: () => branch } });
	const fire = async (event: string, payload: Record<string, unknown> = {}) => {
		let last: { details?: Record<string, unknown> } | undefined;
		for (const handler of handlers.get(event) ?? []) {
			const changed = await handler(payload, ctx()) as typeof last;
			if (!changed) continue;
			last = changed;
			Object.assign(payload, changed);
		}
		return last;
	};
	return { branch, fire };
}

let pi: ReturnType<typeof host>;
beforeEach(async () => {
	pi = host();
	await pi.fire("session_start", { reason: "startup" });
});

/** Runs a native edit the way Pi does, with the extension's tool_result handler applied to its details. */
async function nativeEdit(toolCallId: string, edits = [edit], path = "demo.txt") {
	const { cwd } = world();
	const args = { path, edits };
	await pi.fire("tool_execution_start", { toolCallId, toolName: "edit", args });
	await pi.fire("tool_call", { toolCallId, toolName: "edit", input: args });
	const result = await agent.createEditTool(cwd).execute(toolCallId, args);
	const changed = await pi.fire("tool_result", { toolCallId, toolName: "edit", input: args, ...result, isError: false });
	await pi.fire("tool_execution_end", { toolCallId, toolName: "edit", isError: false });
	return { ...result, details: { ...result.details, ...changed?.details } };
}

async function nativeWrite(toolCallId: string, args: { path: string; content: string }) {
	const { cwd } = world();
	await pi.fire("tool_execution_start", { toolCallId, toolName: "write", args });
	await pi.fire("tool_call", { toolCallId, toolName: "write", input: args });
	const result = await agent.createWriteTool(cwd).execute(toolCallId, args);
	const changed = await pi.fire("tool_result", { toolCallId, toolName: "write", input: args, ...result, isError: false });
	await pi.fire("tool_execution_end", { toolCallId, toolName: "write", isError: false });
	return { ...result, details: changed?.details };
}

function editRow(toolCallId: string, path = "demo.txt") {
	const { cwd } = world();
	const renderResult = createEditRenderers(cwd).renderResult!;
	const redraws: Array<() => void> = [];
	const state: Record<string, unknown> = {};
	const context = { args: { path }, cwd, state, toolCallId, invalidate: () => redraws.shift()?.() } as unknown as Parameters<typeof renderResult>[3];
	return {
		state,
		redrawn: () => new Promise<void>((resolve) => { redraws.push(resolve); }),
		render: (result: any, expanded: boolean) => stripAnsi(renderResult(result, { expanded, isPartial: false }, theme as any, context).render(120).join("\n")),
	};
}

/** The row's expanded drawing once its file read has settled. */
async function settled(row: ReturnType<typeof editRow>, result: any): Promise<string> {
	const redrawn = row.redrawn();
	row.render(result, true);
	await redrawn;
	return row.render(result, true);
}

test("an edit row draws the whole file while the file still matches the hash taken at the edit", async () => {
	const { cwd } = world();
	useFileContext();
	writeFileSync(join(cwd, "demo.txt"), before);
	const result = await nativeEdit("edit-exact");
	expect(result.details.kendexFileHash).toMatch(/^[0-9a-f]{64}$/);
	const row = editRow("edit-exact");
	const expanded = await settled(row, result);
	expect(expanded).toContain("· whole file");
	expect(expanded).not.toContain("whole file:");
	expect(expanded).toContain("line 20");
	expect(expanded).toContain("line 39");
	expect(row.render(result, false)).not.toContain("line 20");
});

test("an edit row keeps its hunks and says so when the file changed after the edit, even outside its lines", async () => {
	const { cwd } = world();
	useFileContext();
	writeFileSync(join(cwd, "demo.txt"), before);
	const first = await nativeEdit("edit-first");
	await nativeEdit("edit-later", [{ oldText: "line 30\n", newText: "line 30 LATER_EDIT\n" }]);
	const row = editRow("edit-first");
	const expanded = await settled(row, first);
	expect(expanded).toContain("whole file: changed since this edit");
	expect(expanded).not.toContain("LATER_EDIT");
	expect(expanded).not.toContain("line 20");
});

test("an expanded write verifies its saved payload and falls back after the file is overwritten", async () => {
	const { cwd } = world();
	useFileContext();
	const path = "demo.txt";
	writeFileSync(join(cwd, path), before);
	const args = { path, content: after };
	const result = await nativeWrite("write-checked", args);
	const row = componentRow("write", "write-checked", args, result);
	const initial = await row.expand();
	expect(initial).toContain("· whole file");
	expect(initial).toContain("line 20");
	row.component.setExpanded(false);
	writeFileSync(join(cwd, path), after.replace("line 20", "LATER_WRITE"));
	expect(await row.expand()).toContain("whole file: changed since this write");
	expect(row.frame()).not.toContain("LATER_WRITE");
	expect(result.details?.kendexFileHash).toBe(digest(Buffer.from(after)));
});

test("a native write to a ~ path draws its old side from the file it replaced", async () => {
	const { cwd } = world();
	useFileContext();
	writeFileSync(join(cwd, "demo.txt"), before.replace("line 10", "ACTUAL_OLD_10"));
	const args = { path: `~/${relative(homedir(), realpathSync(cwd))}/demo.txt`, content: before.replace("line 10", "ACTUAL_NEW_10") };
	const frame = await componentRow("write", "write-home", args, await nativeWrite("write-home", args)).expand();
	expect(readFileSync(join(cwd, "demo.txt"), "utf8")).toBe(args.content);
	expect(frame).toContain("· whole file");
	expect(frame).toMatch(/- ACTUAL_OLD_10/);
	expect(frame).toMatch(/\+ ACTUAL_NEW_10/);
});

test("with the default hunks, an edit records no hash, reads no file, and draws as before", async () => {
	const { cwd } = world();
	writeFileSync(join(cwd, "demo.txt"), before);
	const args = { path: "demo.txt", edits: [{ oldText: "line 2\n", newText: "line 2 changed\n" }] };
	const native: any = await agent.createEditTool(cwd).execute("native", args);
	writeFileSync(join(cwd, "demo.txt"), before);
	const result = await nativeEdit("edit-default");
	expect(result).toEqual(native);
	const row = editRow("edit-default");
	const expanded = row.render(result, true);
	expect(expanded).not.toContain("whole file");
	expect(expanded).not.toContain("line 20");
	expect(row.state).toEqual({});
	await pi.fire("tool_result", { toolCallId: "write-default", toolName: "write", input: {}, isError: false });
	expect(writeRow(cwd, "write-default")(true)).not.toContain("whole file");
	expect(writeRow(cwd, "write-default")(true)).not.toContain("line 20");
});

test("an edit made before the setting was on keeps its hunks, says so, and reads no file", async () => {
	const { cwd } = world();
	writeFileSync(join(cwd, "demo.txt"), before);
	const result = await nativeEdit("edit-unrecorded");
	useFileContext();
	const row = editRow("edit-unrecorded");
	expect(row.render(result, true)).toContain("whole file: not recorded");
	expect(row.state).toEqual({});
});

test("no hash when a parallel edit to the same file is still running", async () => {
	const { cwd } = world();
	useFileContext();
	writeFileSync(join(cwd, "demo.txt"), before);
	await pi.fire("tool_execution_start", { toolCallId: "edit-parallel", toolName: "edit", args: { path: "./demo.txt", edits: [] } });
	const result = await nativeEdit("edit-racing");
	expect(result.details.kendexFileHash).toBeUndefined();
});

for (const kind of ["edit", "write"] as const) {
	test(`an @-prefixed native ${kind} keeps its hunks, since Pi versions resolve the path differently`, async () => {
		const { cwd } = world();
		useFileContext();
		const path = "@demo.txt";
		const content = before.replace(edit.oldText, edit.newText);
		for (const name of ["demo.txt", path]) writeFileSync(join(cwd, name), before);
		const result = kind === "edit" ? await nativeEdit("alias", [edit], path) : await nativeWrite("alias", { path, content });
		expect(["demo.txt", path].filter((name) => readFileSync(join(cwd, name), "utf8") === content)).toHaveLength(1);
		expect(result.details?.kendexFileHash).toBeUndefined();
		const frame = await componentRow(kind, "alias", { path, content }, result).expand();
		expect(frame).toContain("whole file: not recorded");
		expect(frame).not.toContain("line 20");
	});
}

test("a delayed edit in a real Pi batch cannot certify the write beside it, which keeps its own hash", async () => {
	const { cwd, agent: agentDir } = world();
	useFileContext();
	writeFileSync(join(agentDir, "settings.json"), readFileSync(join(cwd, ".pi", "settings.json")));
	writeFileSync(join(cwd, "demo.txt"), before);
	const laterText = before.replace(edit.oldText, edit.newText).replace("line 30", "LATER_WRITE_30");
	const writerEnded = Promise.withResolvers<void>();
	const factory: agent.ExtensionFactory = (api) => {
		const core = createFauxCore({ api: "whole-file-faux", provider: "whole-file-faux", models: [{ id: "scripted", contextWindow: 200_000, maxTokens: 1000 }] });
		core.setResponses([
			() => fauxAssistantMessage([fauxToolCall("edit", { path: "demo.txt", edits: [edit] }), fauxToolCall("write", { path: "demo.txt", content: laterText })], { stopReason: "toolUse" }),
			() => fauxAssistantMessage([fauxText("done")]),
		]);
		api.registerProvider("whole-file-faux", { api: core.api as never, baseUrl: "http://whole-file.invalid", apiKey: "unused", streamSimple: core.streamSimple as never,
			models: [{ id: "scripted", name: "scripted", reasoning: false, input: ["text"], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 200_000, maxTokens: 1000 }] });
		api.on("tool_result", async (event) => { if (event.toolName === "edit") await writerEnded.promise; });
		registerWholeFileEvents(api);
		api.on("tool_execution_end", (event) => { if (event.toolName === "write") writerEnded.resolve(); });
	};
	const resourceLoader = new agent.DefaultResourceLoader({ cwd, agentDir, noExtensions: true, noSkills: true, noPromptTemplates: true, noThemes: true, noContextFiles: true, extensionFactories: [factory] });
	await resourceLoader.reload();
	const { session } = await agent.createAgentSession({ cwd, agentDir, resourceLoader, sessionManager: agent.SessionManager.inMemory(cwd), settingsManager: agent.SettingsManager.inMemory({ compaction: { enabled: false } }), tools: ["edit", "write"] });
	try {
		await session.bindExtensions({ uiContext: { ...session.extensionRunner.createContext().ui } });
		await session.setModel(session.modelRuntime.getModel("whole-file-faux", "scripted")!);
		await session.prompt("Run both tools.");
		const result = session.messages.find((message) => message.role === "toolResult" && message.toolName === "edit");
		expect(result).toMatchObject({ isError: false });
		expect(readFileSync(join(cwd, "demo.txt"), "utf8")).toBe(laterText);
		expect(result).not.toHaveProperty("details.kendexFileHash");
		const written = session.messages.find((message) => message.role === "toolResult" && message.toolName === "write");
		expect(written).toMatchObject({ isError: false });
		if (written?.role !== "toolResult") throw new Error("No native write result");
		expect((written.details as { kendexFileHash?: string } | undefined)?.kendexFileHash).toBe(digest(Buffer.from(laterText)));
	} finally {
		session.dispose();
	}
});

test("an edit keeps its hash beside a write that creates another file", async () => {
	const { cwd } = world();
	useFileContext();
	writeFileSync(join(cwd, "demo.txt"), before);
	const input = { path: "new.txt", content: "new\n" };
	await pi.fire("tool_execution_start", { toolCallId: "creates", toolName: "write", args: input });
	await pi.fire("tool_call", { toolCallId: "creates", toolName: "write", input });
	const result = await nativeEdit("beside-create");
	expect(result.details.kendexFileHash).toBe(digest(readFileSync(join(cwd, "demo.txt"))));
	expect(await settled(editRow("beside-create"), result)).toContain("· whole file");
});

test("a call that another tool makes gets no hash and no place among the newest rows", async () => {
	const { cwd } = world();
	useFileContext();
	writeFileSync(join(cwd, "demo.txt"), before);
	const result = await nativeEdit("own-row");
	for (let index = 0; index < 32; index++) {
		const event = { toolCallId: `nested-${index}`, parentToolCallId: "script", toolName: "write", input: { path: "nested.txt", content: "nested\n" }, isError: false };
		expect((await pi.fire("tool_result", event))?.details?.kendexFileHash).toBeUndefined();
	}
	expect(await settled(editRow("own-row"), result)).toContain("· whole file");
});

for (const [label, content] of [
	["a byte order mark", `\uFEFF${before}`],
	["a lone carriage return", before.replace("line 1\n", "line 1\r")],
	["terminal color codes", before.replace("line 4", "\x1b[31mline 4\x1b[0m")],
] as const) {
	test(`an edit of an untouched file with ${label} draws the whole file`, async () => {
		const { cwd } = world();
		useFileContext();
		writeFileSync(join(cwd, "demo.txt"), content);
		const expanded = await settled(editRow("spelled"), await nativeEdit("spelled"));
		expect(expanded).toMatch(/· whole file\s*$/m);
		expect(expanded).toContain("line 39");
	});
}

test("a file rewritten before the edit's hash was taken keeps the hunks without blaming a later change", async () => {
	const { cwd } = world();
	useFileContext();
	const path = join(cwd, "demo.txt");
	writeFileSync(path, before);
	const args = { path: "demo.txt", edits: [edit] };
	await pi.fire("tool_execution_start", { toolCallId: "raced", toolName: "edit", args });
	const result: any = await agent.createEditTool(cwd).execute("raced", args);
	writeFileSync(path, "OTHER_PROCESS\n" + readFileSync(path, "utf8"));
	const changed = await pi.fire("tool_result", { toolCallId: "raced", toolName: "edit", input: args, ...result, isError: false });
	const expanded = await settled(editRow("raced"), { ...result, details: { ...result.details, ...changed?.details } });
	expect(expanded).toContain("whole file: does not match this diff");
	expect(expanded).not.toContain("changed since");
	expect(expanded).not.toContain("OTHER_PROCESS");
});

for (const [limit, whole] of [[41, true], [40, false]] as const) {
	test(`a whole file of 41 diff lines ${whole ? "opens" : "keeps its hunks"} with a limit of ${limit}`, async () => {
		const { cwd } = world();
		useFileContext({ diffExpandedLines: limit });
		writeFileSync(join(cwd, "demo.txt"), before);
		const result = await nativeEdit("limited", [{ oldText: "line 39\n", newText: "line 39 changed\n" }]);
		const expanded = await settled(editRow("limited"), result);
		expect(expanded).toContain("line 39 changed");
		expect(expanded.includes("line 20")).toBe(whole);
		expect(expanded.includes("whole file: over 40 diff lines")).toBe(!whole);
	});
}

test("the whole file keeps the side-by-side view of its hunks, however long its other lines are", async () => {
	const { cwd } = world();
	useFileContext();
	process.env.COLUMNS = "160";
	const longLine = (index: number) => `line ${index} ${"wide ".repeat(30)}TAIL_${index}`;
	writeFileSync(join(cwd, "demo.txt"), file(40, (index) => index < 20 ? `line ${index}` : longLine(index)));
	const row = editRow("split");
	const result = await nativeEdit("split");
	const sideBySide = (frame: string) => frame.split("\n").some((line) => line.startsWith("┌") && line.includes("┬"));
	const redrawn = row.redrawn();
	expect(sideBySide(row.render(result, true))).toBe(true);
	await redrawn;
	const whole = row.render(result, true);
	expect(whole).toMatch(/· whole file\s*$/m);
	expect(sideBySide(whole)).toBe(true);
	expect(whole).toContain("TAIL_39");
});

for (const [label, changedBytes] of [
	["an invalid UTF-8 byte that decodes to the same replacement character", (bytes: Buffer) => {
		const offset = bytes.indexOf(Buffer.from("\uFFFD"));
		expect(offset).toBeGreaterThan(0);
		const changed = Buffer.concat([bytes.subarray(0, offset), Buffer.from([0xff]), bytes.subarray(offset + 3)]);
		expect(changed.toString("utf8")).toBe(bytes.toString("utf8"));
		return changed;
	}],
	["one missing final newline", (bytes: Buffer) => {
		expect(bytes.at(-1)).toBe(10);
		return bytes.subarray(0, -1);
	}],
] as const) {
	test(`an edit warns about ${label}`, async () => {
		const { cwd } = world();
		useFileContext();
		const path = join(cwd, "demo.txt");
		writeFileSync(path, before.replace("line 30", "\uFFFD"));
		const result = await nativeEdit("bytes");
		const bytes = readFileSync(path);
		writeFileSync(path, changedBytes(bytes));
		expect(digest(readFileSync(path))).not.toBe(digest(bytes));
		expect(await settled(editRow("bytes"), result)).toContain("whole file: changed since this edit");
		expect(result.details.kendexFileHash).toBe(digest(bytes));
	});
}

function componentRow(kind: "edit" | "write", id: string, args: { path: string; content?: string }, result: Parameters<agent.ToolExecutionComponent["updateResult"]>[0]) {
	const { cwd } = world();
	agent.initTheme("dark");
	let request = Promise.withResolvers<void>();
	const renderers = kind === "edit" ? createEditRenderers(cwd) : createWriteRenderers(cwd);
	const component = new agent.ToolExecutionComponent(kind, id, args, {}, renderers,
		{ requestRender: () => request.resolve() } as ConstructorParameters<typeof agent.ToolExecutionComponent>[5], cwd);
	component.updateResult(result, false);
	const frame = () => stripAnsi(component.render(100).join("\n"));
	return {
		component,
		frame,
		async expand() {
			request = Promise.withResolvers();
			component.setExpanded(true);
			const immediate = frame();
			if (immediate.includes("whole file")) return immediate;
			await request.promise;
			return frame();
		},
	};
}

test("expanding the same edit row again rechecks a deleted file", async () => {
	const { cwd } = world();
	useFileContext();
	const path = "demo.txt";
	writeFileSync(join(cwd, path), before);
	const result = await nativeEdit("deleted");
	const row = componentRow("edit", "deleted", { path }, result);
	expect(await row.expand()).toContain("· whole file");
	row.component.setExpanded(false);
	unlinkSync(join(cwd, path));
	expect(await row.expand()).toContain("whole file: changed since this edit");
	expect(row.frame()).not.toContain("line 20");
});

test("rolling arrivals evict whole text and drawing without toggling old rows", async () => {
	const { cwd } = world();
	useFileContext();
	const rows: ReturnType<typeof componentRow>[] = [];
	for (let index = 0; index < 34; index++) {
		const path = `edit-${index}.txt`;
		const id = `rolling-${index}`;
		writeFileSync(join(cwd, path), before);
		const row = componentRow("edit", id, { path }, await nativeEdit(id, [edit], path));
		expect(await row.expand()).toContain("· whole file");
		rows.push(row);
	}
	const holdingText = (row: ReturnType<typeof componentRow>) =>
		(row.component as unknown as { rendererState: { kendexWholeFile?: { check: { kind: string } } } }).rendererState.kendexWholeFile?.check.kind === "exact";
	const drawsWholeFile = (row: ReturnType<typeof componentRow>) => /· whole file\s*$/m.test(row.frame());
	expect(rows.filter(drawsWholeFile)).toHaveLength(32);
	expect(rows.filter(holdingText)).toHaveLength(32);
	expect(rows[0]!.frame()).toContain("whole file: newest 32 rows only");
	expect(rows[0]!.frame()).not.toContain("line 20");

	pi.branch.push({ type: "message", message: { role: "toolResult", toolCallId: "rolling-33", toolName: "edit", isError: false } });
	await pi.fire("session_tree");
	expect(rows.filter(drawsWholeFile)).toEqual([rows.at(-1)]);
	expect(rows.filter(holdingText)).toEqual([rows.at(-1)]);
});

function writeRow(cwd: string, toolCallId: string) {
	const renderResult = createWriteRenderers(cwd).renderResult!;
	const result = attachDiffDetails({ content: [{ type: "text", text: "ok" }] }, textSnapshot(before), textSnapshot(after), "demo.txt");
	const context = { args: { path: "demo.txt", content: after }, cwd, state: {}, toolCallId } as unknown as Parameters<typeof renderResult>[3];
	return (expanded: boolean) => stripAnsi(renderResult(result, { expanded, isPartial: false }, theme as any, context).render(120).join("\n"));
}
