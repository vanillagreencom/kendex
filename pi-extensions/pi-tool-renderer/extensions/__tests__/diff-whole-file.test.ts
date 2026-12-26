import { afterEach, expect, test } from "bun:test";
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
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
type ToolResult = Extract<agent.AgentSession["messages"][number], { role: "toolResult" }>;

async function nativeSession(turns: Mutation[][], file: boolean, beforeRendererResult?: agent.ExtensionFactory) {
	const { cwd, agent: agentDir } = world();
	writeFileSync(join(agentDir, "settings.json"), JSON.stringify({
		kendex: { extensionManager: { config: {
			"@vanillagreen/pi-tool-renderer": { renderMutationTools: true, ...(file ? { diffExpandedContext: "file" } : {}) },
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
		extensionFactories: beforeRendererResult ? [provider, beforeRendererResult, toolRenderer] : [provider, toolRenderer],
	});
	await resourceLoader.reload();
	const { session } = await agent.createAgentSession({ cwd, agentDir, resourceLoader, sessionManager: agent.SessionManager.inMemory(cwd),
		settingsManager: agent.SettingsManager.inMemory({ compaction: { enabled: false } }), tools: ["edit", "write"] });
	await session.bindExtensions({ uiContext: { ...session.extensionRunner.createContext().ui } });
	await session.setModel(session.modelRuntime.getModel("mutation-faux", "scripted")!);
	const result = (kind: Mutation[0]) => {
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

for (const columns of [100, 180]) {
	test(`40-line native edit and write expand and recheck at ${columns} columns`, async () => {
		process.env.COLUMNS = String(columns);
		const calls: Mutation[] = [["edit", edit], ["write", write]];
		for (const [, args] of calls) writeFileSync(join(world().cwd, args.path), text(oldLines));
		const { session, result, close } = await nativeSession([calls], true);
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
				for (const line of newLines) expect(expanded).toContain(line);
				for (const line of [oldLines[0], oldLines[39]]) expect(expanded).toContain(`- ${line}`);
				for (const line of [newLines[0], newLines[39]]) expect(expanded).toContain(`+ ${line}`);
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
	const { session, result, close } = await nativeSession([[call]], true, delayed);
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
		const oldest = toolRow(session, call, first.toolCallId, 100);
		oldest.component.updateResult(first);
		expect(await oldest.afterRedraw(() => oldest.component.setExpanded(true))).toContain("line_20");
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
