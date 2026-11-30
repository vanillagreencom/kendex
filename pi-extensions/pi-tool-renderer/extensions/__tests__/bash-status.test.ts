import { afterEach, beforeEach, expect, test } from "bun:test";
import type { Theme, ToolRenderers } from "@earendil-works/pi-coding-agent";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { clearPackageConfigCache } from "../tool-renderer/package-config.js";
import { CONFIG_ID } from "../tool-renderer/settings.js";
import { clearStackState, newStackItem, renderStackItemText, setStackItemResultText, STACK_MAX_ITEMS, stackItems } from "../tool-renderer/stack.js";
import { commandExit } from "../tool-renderer/text.js";
import { createBashRenderers } from "../tool-renderer/tools.js";
import { useWorld } from "./helpers/world.js";

const world = useWorld();
const theme = { fg: (color: string, text: string) => `[${color}]${text}[/]`, bold: (text: string) => text } as Theme;
let definition: ToolRenderers;
beforeEach(() => {
	definition = createBashRenderers(world().cwd);
});
afterEach(clearStackState);

const cases = [
	{ name: "success", text: "hello", isError: false, status: "exit 0" },
	{ name: "success mentioning an exit code", text: "the manual says exit 99", isError: false, status: "exit 0" },
	{ name: "success printing Pi's footer", text: "Command exited with code 99", isError: false, status: "exit 0" },
	{ name: "nonzero exit", text: "failure\n\nCommand exited with code 23", isError: true, status: "exit 23" },
	{ name: "timeout", text: "Command timed out after 1 seconds", isError: true, status: "failed" },
	{ name: "cancellation", text: "Command aborted", isError: true, status: "failed" },
];
for (const row of cases) {
	test(`standalone status: ${row.name}`, () => {
		const output = definition.renderResult!(
			{ content: [{ type: "text", text: row.text }], details: undefined },
			{ expanded: false, isPartial: false }, theme,
			{ args: { command: "probe" }, cwd: world().cwd, state: {}, isError: row.isError, toolCallId: row.name,
				executionStarted: true, argsComplete: true, isPartial: false, expanded: false, showImages: false, invalidate() {} },
		).render(200).join("\n");
		expect(output).toContain(`[${row.isError ? "error" : "success"}]${row.status}[/]`);
	});
	test(`grouped status: ${row.name}`, () => {
		const item = newStackItem("bash", row.name, { command: "probe" }, "batch");
		setStackItemResultText(item, row.text, row.isError, false);
		const output = renderStackItemText(item, theme, false, world().cwd);
		expect(output).toContain(row.isError ? "[error]failed[/]" : "[success]exit 0[/]");
	});
}

for (const [text, expected] of [
	["output\n\nCommand exited with code 23", 23],
	["output\r\n\r\nCommand exited with code 23\r\n", 23],
	["the manual says exit 99", null],
	["Command exited with code 23\nmore output", null],
] as const) {
	test(`exit footer: ${JSON.stringify(text)}`, () => expect(commandExit(text)).toBe(expected));
}

for (const layout of ["pending", "standalone", "anchor-list", "rows-child", "rows-anchor", "rows-single", "rows-outside"] as const) {
	test(`Bash command expansion: ${layout}`, () => {
		const { cwd } = world();
		const rows = layout.startsWith("rows-");
		if (layout === "anchor-list" || rows) {
			const config = { [CONFIG_ID]: { stackToolCalls: true, stackChildDisplay: rows ? "rows" : "anchor-list" } };
			writeFileSync(join(cwd, ".pi", "settings.json"), JSON.stringify({ kendex: { extensionManager: { config } } }));
			clearPackageConfigCache();
		}
		const firstLine = `echo ${"a".repeat(100)}`;
		const lastLine = "echo command-ending";
		const args = { command: `${firstLine}\n${lastLine}` };
		const result = { content: [{ type: "text" as const, text: "command-output" }], details: undefined };
		const isPartial = layout === "pending";
		const context = {
			args, cwd, state: {}, isError: false, toolCallId: "long-command", executionStarted: true,
			argsComplete: true, isPartial, showImages: false, lastComponent: undefined, invalidate() {},
		};
		const renderResult = (expanded: boolean, overrides?: Partial<typeof context>) =>
			definition.renderResult!(result, { expanded, isPartial }, theme, { ...context, ...overrides, expanded });
		if (layout === "rows-anchor") renderResult(false);
		const neighbor = { args: { command: "echo neighbor" }, toolCallId: "neighbor" };
		if (layout === "rows-anchor" || layout === "rows-child") renderResult(false, neighbor);
		if (layout === "rows-outside") {
			for (let index = 0; index < STACK_MAX_ITEMS; index++) {
				renderResult(false, { ...neighbor, toolCallId: `history-${index}` });
			}
		}
		for (const expanded of [false, true]) {
			const component = isPartial
				? definition.renderCall!(args, theme, { ...context, expanded })
				: renderResult(expanded);
			const output = component.render(240).join("\n");
			if (expanded) {
				expect(output).toContain(firstLine);
				expect(output).toContain(lastLine);
			} else {
				if (rows && layout !== "rows-child") expect(output).not.toContain("Bash $ ");
				else expect(output).toContain("…");
				expect(output).not.toContain(lastLine);
			}
			expect(output.includes("command-output")).toBe(expanded && (layout === "standalone" || layout === "anchor-list"));
		}
		if (layout === "rows-outside") expect(stackItems.has(context.toolCallId)).toBe(false);
	});
}
