import { afterEach, expect, test } from "bun:test";
import { mkdirSync, readFileSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, relative } from "node:path";
import { createFauxCore, fauxAssistantMessage, fauxText, fauxToolCall } from "@earendil-works/pi-ai";
import * as agent from "@earendil-works/pi-coding-agent";
import toolRenderer from "../tool-renderer.js";
import { stripAnsi } from "../tool-renderer/ansi.js";
import { clearPackageConfigCache } from "../tool-renderer/package-config.js";
import { useWorld } from "./helpers/world.js";

const world = useWorld();
const savedColumns = process.env.COLUMNS;
afterEach(() => {
	if (savedColumns === undefined) delete process.env.COLUMNS;
	else process.env.COLUMNS = savedColumns;
});
const oldLines = Array.from({ length: 40 }, (_, index) => `line_${String(index + 1).padStart(2, "0")}`);
const newLines = ["NEW_FIRST", ...oldLines.slice(1, -1), "NEW_LAST"];
const text = (lines: string[]) => `${lines.join("\n")}\n`;
const edit = { path: "edit.txt", edits: [{ oldText: oldLines[0]!, newText: newLines[0]! }, { oldText: oldLines[39]!, newText: newLines[39]! }] };
const write = { path: "write.txt", content: text(newLines) };

type Mutation = ["edit", typeof edit] | ["write", typeof write];
type NativeCall = Mutation | ["bash", { command: string }];
type ToolResult = Extract<agent.AgentSession["messages"][number], { role: "toolResult" }>;

async function nativeSession(turns: NativeCall[][], file: boolean, options: { beforeRendererResult?: agent.ExtensionFactory; expandedLines?: number } = {}) {
	const { cwd, agent: agentDir } = world();
	writeFileSync(join(agentDir, "settings.json"), JSON.stringify({
		kendex: { extensionManager: { config: {
			"@vanillagreen/pi-tool-renderer": { renderMutationTools: true, ...(file ? { diffExpandedContext: "file" } : {}), diffExpandedLines: options.expandedLines },
		} } },
	}));
	clearPackageConfigCache();
	agent.initTheme("dark", false);
	const core = createFauxCore({ api: "mutation-faux", provider: "mutation-faux", models: [{ id: "scripted", contextWindow: 200_000, maxTokens: 1000 }] });
	core.setResponses(turns.flatMap((calls) => [
		() => fauxAssistantMessage(calls.map(([kind, args]) => fauxToolCall(kind, args)), { stopReason: "toolUse" }),
		() => fauxAssistantMessage([fauxText("done")]),
	]));
	const provider: agent.ExtensionFactory = (api) => {
		api.registerProvider("mutation-faux", {
			api: core.api as never, baseUrl: "http://mutation.invalid", apiKey: "unused", streamSimple: core.streamSimple as never,
			models: [{ id: "scripted", name: "scripted", reasoning: false, input: ["text"], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 200_000, maxTokens: 1000 }],
		});
	};
	const resourceLoader = new agent.DefaultResourceLoader({
		cwd, agentDir, noExtensions: true, noSkills: true, noPromptTemplates: true, noThemes: true, noContextFiles: true,
		extensionFactories: options.beforeRendererResult ? [provider, options.beforeRendererResult, toolRenderer] : [provider, toolRenderer],
	});
	await resourceLoader.reload();
	const { session } = await agent.createAgentSession({ cwd, agentDir, resourceLoader, sessionManager: agent.SessionManager.inMemory(cwd),
		settingsManager: agent.SettingsManager.inMemory({ compaction: { enabled: false } }), tools: ["edit", "write", "bash"] });
	await session.bindExtensions({ uiContext: { ...session.extensionRunner.createContext().ui } });
	await session.setModel(session.modelRuntime.getModel("mutation-faux", "scripted")!);
	const result = (kind: NativeCall[0]) => {
		const found = session.messages.findLast((message): message is ToolResult => message.role === "toolResult" && message.toolName === kind);
		if (!found || found.isError) throw new Error(`No successful native ${kind} result ${JSON.stringify(found?.content)}`);
		return found;
	};
	return { session, result, async close() {
		await session.extensionRunner.emit({ type: "session_shutdown", reason: "quit" });
		session.dispose();
	} };
}

function toolRow(session: agent.AgentSession, [kind, args]: Mutation, id: string, columns: number) {
	let redraw = Promise.withResolvers<void>();
	const ui = { requestRender: () => redraw.resolve() } as ConstructorParameters<typeof agent.ToolExecutionComponent>[5];
	const renderer = session.extensionRunner.resolveToolRenderers(kind, () => undefined);
	const component = new agent.ToolExecutionComponent(kind, id, args, {}, renderer, ui, world().cwd);
	const frame = () => stripAnsi(component.render(columns).join("\n"));
	return {
		component,
		frame,
		async afterRedraw(action: () => void) {
			redraw = Promise.withResolvers();
			action();
			await redraw.promise;
			return frame();
		},
	};
}

for (const [columns, limit] of [[100, undefined], [180, undefined], [100, 40]] as const) {
	test(`40-line native edit and write at ${columns} columns with ${limit ?? "default"} diff line limit`, async () => {
		process.env.COLUMNS = String(columns);
		const calls: Mutation[] = [["edit", edit], ["write", write]];
		for (const [, args] of calls) writeFileSync(join(world().cwd, args.path), text(oldLines));
		const { session, result, close } = await nativeSession([calls], true, { expandedLines: limit });
		try {
			await session.prompt("Change the first and last lines.");
			for (const call of calls) {
				const [kind, args] = call;
				const native = result(kind);
				const row = toolRow(session, call, native.toolCallId, columns);
				row.component.setArgsComplete();
				row.component.markExecutionStarted();
				row.component.updateResult(native);
				expect(row.frame()).not.toContain("line_20");
				const expanded = await row.afterRedraw(() => row.component.setExpanded(true));
				expect(expanded.split("\n").some((line) => line.startsWith("┌") && line.includes("┬"))).toBe(columns === 180);
				for (const line of [oldLines[0], oldLines[39]]) expect(expanded).toContain(`- ${line}`);
				for (const line of [newLines[0], newLines[39]]) expect(expanded).toContain(`+ ${line}`);
				if (limit !== undefined) {
					expect(expanded).not.toContain("line_20");
					continue;
				}
				for (const line of newLines) expect(expanded).toContain(line);
				row.component.setExpanded(false);
				writeFileSync(join(world().cwd, args.path), text(newLines).replace("line_20", "LATER_VERSION"));
				const changed = await row.afterRedraw(() => row.component.setExpanded(true));
				expect(changed).toContain("+ NEW_FIRST");
				expect(changed).toContain("+ NEW_LAST");
				expect(changed).not.toContain("line_20");
				expect(changed).not.toContain("LATER_VERSION");
			}
		} finally {
			await close();
		}
	});
}

test("a rewrite before the edit result handler cannot supply the edit's unchanged lines", async () => {
	const path = join(world().cwd, edit.path);
	writeFileSync(path, text(oldLines));
	const call: Mutation = ["edit", { path: edit.path, edits: [
		{ oldText: oldLines[0]!, newText: "INSERTED\nNEW_FIRST" },
		{ oldText: `${oldLines[39]}\n`, newText: "" },
	] }];
	const delayed: agent.ExtensionFactory = (api) => {
		api.on("tool_result", (event) => {
			if (event.toolName !== "edit" || event.isError) return;
			writeFileSync(path, readFileSync(path, "utf8").replace("line_20", "LATER_VERSION"));
		});
	};
	const { session, result, close } = await nativeSession([[call]], true, { beforeRendererResult: delayed });
	try {
		await session.prompt("Insert a line at the top and delete the last line.");
		const native = result("edit");
		const row = toolRow(session, call, native.toolCallId, 100);
		row.component.updateResult(native);
		const changed = await row.afterRedraw(() => row.component.setExpanded(true));
		expect(changed).toContain("+ INSERTED");
		expect(changed).not.toContain("LATER_VERSION");
		expect(changed).not.toContain("line_20");
		row.component.setExpanded(false);
		writeFileSync(path, readFileSync(path, "utf8").replace("LATER_VERSION", "line_20"));
		const restored = await row.afterRedraw(() => row.component.setExpanded(true));
		expect(restored).toContain("line_20");
	} finally {
		await close();
	}
});

for (const sibling of ["edit", "write"] as const) {
	test(`parallel same-file edit and ${sibling} do not use a stale pre-image`, async () => {
		const path = join(world().cwd, edit.path);
		writeFileSync(path, text(oldLines));
		const first: Mutation = ["edit", { path: edit.path, edits: [edit.edits[0]!] }];
		const second: Mutation = sibling === "edit"
			? ["edit", { path: `./${edit.path}`, edits: [edit.edits[1]!] }]
			: ["write", { path: `./${edit.path}`, content: text([oldLines[0]!, ...newLines.slice(1)]) }];
		const { session, result, close } = await nativeSession([[first, second]], true);
		try {
			await session.prompt("Run both changes in one tool batch.");
			const native = result(sibling);
			expect(native.details).not.toHaveProperty("kendexFileHash");
			const row = toolRow(session, second, native.toolCallId, 100);
			row.component.updateResult(native);
			row.component.setExpanded(true);
			if (sibling === "write") {
				expect(row.frame()).toContain("- line_40");
				expect(row.frame()).toContain("+ NEW_LAST");
				return;
			}
			const edited = readFileSync(path, "utf8");
			expect(edited).toBe(text(newLines));
			writeFileSync(path, edited.replace(newLines[0]!, oldLines[0]!));
			expect(row.frame()).toContain("+ NEW_LAST");
			expect(row.frame()).not.toContain("line_20");
		} finally {
			await close();
		}
	});
}

test("distinct native writes retain whole-file diffs when one creates parent directories", async () => {
	const existing: Mutation = ["write", write];
	const creating: Mutation = ["write", { ...write, path: "new-folder/subfolder/new.txt" }];
	writeFileSync(join(world().cwd, write.path), text(oldLines));
	const { session, close } = await nativeSession([[existing, creating]], true);
	try {
		await session.prompt("Replace the existing file and create another file.");
		const results = session.messages.filter((message): message is ToolResult => message.role === "toolResult");
		expect(results).toHaveLength(2);
		for (const [index, call] of [existing, creating].entries()) {
			const native = results[index]!;
			expect(native.isError).toBe(false);
			expect(native.details).toHaveProperty("kendexFileHash");
			const row = toolRow(session, call, native.toolCallId, 100);
			row.component.updateResult(native);
			const frame = await row.afterRedraw(() => row.component.setExpanded(true));
			expect(frame).toContain("line_20");
			expect(frame).toContain("+ NEW_LAST");
			if (index === 0) expect(frame).toContain("- line_01");
		}
	} finally {
		await close();
	}
});

test("native writes using two spellings of one new target retain hunks and omit fingerprints", async () => {
	const { cwd } = world();
	mkdirSync(join(cwd, "real"));
	symlinkSync("real", join(cwd, "alias"), "dir");
	const calls: Mutation[] = ["real", "alias"].map((prefix) => ["write", { ...write, path: `${prefix}/new/file.txt` }]);
	const { session, close } = await nativeSession([calls], true);
	try {
		await session.prompt("Write the same new file by both paths.");
		const results = session.messages.filter((message): message is ToolResult => message.role === "toolResult");
		expect(results).toHaveLength(calls.length);
		for (const native of results) {
			expect(native.isError).toBe(false);
			expect(native.details).toHaveProperty("kendexDiff");
			expect(native.details).not.toHaveProperty("kendexFileHash");
		}
	} finally {
		await close();
	}
});

test("a Bash sibling and subsequent revert cannot supply an edit's whole file", async () => {
	const { cwd } = world();
	const path = join(cwd, edit.path);
	writeFileSync(path, text(oldLines));
	const call: Mutation = ["edit", { path: edit.path, edits: [edit.edits[1]!] }];
	const bash: NativeCall = ["bash", { command: `printf '%s\\n' ${["BASH_FIRST", ...oldLines.slice(1)].join(" ")} > ${edit.path}` }];
	const bashFinished = Promise.withResolvers<void>();
	const orderedExecution: agent.ExtensionFactory = (api) => {
		const nativeEdit = agent.createEditToolDefinition(cwd);
		api.registerTool({ ...nativeEdit, async execute(id, input, signal, update, ctx) {
			// Pi has preflighted the batch. Let Bash finish before the real Edit
			// implementation reads the old file, without relying on process speed.
			await bashFinished.promise;
			return nativeEdit.execute(id, input, signal, update, ctx);
		} });
		api.on("tool_execution_end", (event) => {
			if (event.toolName === "bash") bashFinished.resolve();
		});
	};
	const { session, result, close } = await nativeSession([[bash, call]], true, { beforeRendererResult: orderedExecution });
	try {
		await session.prompt("Rewrite the first line with Bash and edit the last line.");
		result("bash");
		const native = result("edit");
		const updated = readFileSync(path, "utf8");
		expect(updated).toBe(text(["BASH_FIRST", ...newLines.slice(1)]));
		writeFileSync(path, updated.replace("BASH_FIRST", oldLines[0]!));
		expect(native.details).not.toHaveProperty("kendexFileHash");
		const row = toolRow(session, call, native.toolCallId, 100);
		row.component.updateResult(native);
		row.component.setExpanded(true);
		expect(row.frame()).toContain("+ NEW_LAST");
		expect(row.frame()).not.toContain("line_20");
	} finally {
		await close();
	}
});

test("whole-file eligibility follows transcript order after out-of-order tool completion", async () => {
	const incoming: Mutation[] = Array.from({ length: 33 }, (_, index) => ["write", { path: `order-${index}.txt`, content: text(newLines) }]);
	for (const [, input] of incoming) writeFileSync(join(world().cwd, input.path), text(oldLines));
	const releaseFirst = Promise.withResolvers<void>();
	const releaseRest = Promise.withResolvers<void>();
	const completed: string[] = [];
	let live!: agent.AgentSession;
	let firstId: string | undefined;
	let secondId: string | undefined;
	let secondRow: ReturnType<typeof toolRow> | undefined;
	let secondDrawing: Promise<string> | undefined;
	const delayFirst: agent.ExtensionFactory = (api) => {
		api.on("tool_result", async (event) => {
			if (event.input.path === incoming[1]![1].path) {
				secondId = event.toolCallId;
			} else if (event.input.path === incoming[0]![1].path) {
				firstId = event.toolCallId;
				await releaseFirst.promise;
			} else {
				await releaseRest.promise;
			}
		});
		api.on("tool_execution_end", (event) => {
			completed.push(event.toolCallId);
			if (completed.length === incoming.length - 1) releaseFirst.resolve();
			if (event.toolCallId !== secondId) return;
			releaseRest.resolve();
			const row = toolRow(live, incoming[1]!, event.toolCallId, 100);
			row.component.updateResult({ ...event.result, isError: event.isError });
			secondRow = row;
			// Publishing the transcript can redraw the pending hunks before disk
			// verification redraws the whole file.
			const firstRedraw = row.afterRedraw(() => row.component.setExpanded(true));
			const awaiting = row.frame();
			secondDrawing = firstRedraw.then((frame) => frame === awaiting ? row.afterRedraw(() => {}) : frame);
		});
	};
	const { session, close } = await nativeSession([incoming], true, { beforeRendererResult: delayFirst });
	live = session;
	try {
		await session.prompt("Write all 33 files.");
		const results = session.messages.filter((message): message is ToolResult => message.role === "toolResult");
		expect(results).toHaveLength(incoming.length);
		expect(completed[0]).toBe(results[1]!.toolCallId);
		expect(completed.at(-1)).toBe(firstId);
		expect(firstId).toBe(results[0]!.toolCallId);
		expect(await secondDrawing).toContain("line_20");
		expect(secondRow?.frame()).toContain("line_20");
		const assertOldestHunks = () => {
			const oldest = toolRow(session, incoming[0]!, results[0]!.toolCallId, 100);
			oldest.component.updateResult(results[0]!);
			oldest.component.setExpanded(true);
			expect(oldest.frame()).toContain("+ NEW_FIRST");
			expect(oldest.frame()).not.toContain("line_20");
		};
		assertOldestHunks();
		await session.extensionRunner.emit({ type: "session_start", reason: "reload" });
		const restored = toolRow(session, incoming[1]!, results[1]!.toolCallId, 100);
		restored.component.updateResult(results[1]!);
		expect(await restored.afterRedraw(() => restored.component.setExpanded(true))).toContain("line_20");
		assertOldestHunks();
	} finally {
		await close();
	}
});

test("whole-file context shows printable text without file control characters", async () => {
	const inertControls = ["\u0000", "\u001b", "\u0085"];
	const before = text(oldLines.map((line) => line === "line_20" ? line + inertControls.join(" ") : line));
	const after = before.replace(oldLines[0]!, newLines[0]!).replace(oldLines[39]!, newLines[39]!);
	const calls: Mutation[] = [["edit", edit], ["write", { ...write, content: after }]];
	for (const [, input] of calls) writeFileSync(join(world().cwd, input.path), before);
	const { session, result, close } = await nativeSession([calls], true);
	try {
		await session.prompt("Change both files.");
		for (const call of calls) {
			const native = result(call[0]);
			const row = toolRow(session, call, native.toolCallId, 100);
			row.component.updateResult(native);
			const frame = await row.afterRedraw(() => row.component.setExpanded(true));
			expect(frame).toContain("line_20");
			expect(inertControls.some((control) => frame.includes(control))).toBe(false);
		}
	} finally {
		await close();
	}
});

test("an opt-in write with only a final newline change keeps its ordinary drawing", async () => {
	const call: Mutation = ["write", { ...write, content: "line_01\n" }];
	writeFileSync(join(world().cwd, write.path), "line_01");
	const { session, result, close } = await nativeSession([[call]], true);
	try {
		await session.prompt("Add a final newline.");
		const native = result("write");
		const row = toolRow(session, call, native.toolCallId, 100);
		row.component.updateResult(native);
		const collapsed = row.frame();
		row.component.setExpanded(true);
		expect(row.frame()).toBe(collapsed);
		expect(native.details).not.toHaveProperty("kendexFileHash");
	} finally {
		await close();
	}
});

test("a default native ~/ write shows removed lines in the call preview and result", async () => {
	const { cwd } = world();
	const path = `~/${relative(homedir(), realpathSync(cwd))}/write.txt`;
	writeFileSync(join(cwd, "write.txt"), text(oldLines));
	const call: Mutation = ["write", { path, content: text(newLines) }];
	const { session, result, close } = await nativeSession([[call]], false);
	try {
		const preview = toolRow(session, call, "preview", 100);
		preview.component.setArgsComplete();
		const previewFrame = await preview.afterRedraw(() => {});
		await session.prompt("Replace a file under the home prefix.");
		const native = result("write");
		const row = toolRow(session, call, native.toolCallId, 100);
		row.component.updateResult(native);
		expect(readFileSync(join(cwd, "write.txt"), "utf8")).toBe(text(newLines));
		for (const frame of [previewFrame, row.frame()]) {
			expect(frame).toContain(`- ${oldLines[0]}`);
			expect(frame).toContain("+ NEW_FIRST");
		}
		expect(native.details).not.toHaveProperty("kendexFileHash");
	} finally {
		await close();
	}
});

test("whole-file drawing is released on eviction and session shutdown without closing the rows", async () => {
	const call: Mutation = ["write", write];
	writeFileSync(join(world().cwd, write.path), text(oldLines));
	const incoming: Mutation[] = Array.from({ length: 31 }, (_, index) => ["write", { path: `new-${index}.txt`, content: "new\n" }]);
	const last: Mutation = ["write", { path: "last.txt", content: text(newLines) }];
	writeFileSync(join(world().cwd, last[1].path), text(oldLines));
	const { session, result, close } = await nativeSession([[call], incoming, [last]], true);
	let latest: ReturnType<typeof toolRow>;
	try {
		await session.prompt("Write the first file.");
		const first = result("write");
		const original = toolRow(session, call, first.toolCallId, 100);
		original.component.updateResult(first);
		const rebuilt = toolRow(session, call, first.toolCallId, 100);
		rebuilt.component.updateResult(first);
		const oldRedraw = original.afterRedraw(() => original.component.setExpanded(true)).then((frame) => ({ owner: "original", frame }));
		// Replace the component synchronously while its asynchronous disk read
		// is pending. Pi's redraw acknowledgement must go to the current row.
		const newRedraw = rebuilt.afterRedraw(() => rebuilt.component.setExpanded(true)).then((frame) => ({ owner: "rebuilt", frame }));
		const completed = await Promise.race([oldRedraw, newRedraw]);
		expect(completed.owner).toBe("rebuilt");
		expect(completed.frame).toContain("line_20");
		const oldest = toolRow(session, call, first.toolCallId, 100);
		oldest.component.setExpanded(true);
		oldest.component.updateResult(first);
		expect(oldest.frame()).toContain("line_20");
		await session.prompt("Write 31 more files.");
		expect(oldest.frame()).toContain("line_20");
		await session.prompt("Write one more file.");
		expect(oldest.frame()).not.toContain("line_20");
		const final = result("write");
		latest = toolRow(session, last, final.toolCallId, 100);
		latest.component.updateResult(final);
		expect(await latest.afterRedraw(() => latest.component.setExpanded(true))).toContain("line_20");
	} finally {
		await close();
	}
	expect(latest.frame()).not.toContain("line_20");
});
