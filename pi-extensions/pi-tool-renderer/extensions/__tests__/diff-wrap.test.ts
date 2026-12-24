import { afterEach, expect, test } from "bun:test";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import * as agent from "@earendil-works/pi-coding-agent";
import { stripAnsi, visibleWidth } from "../tool-renderer/ansi.js";
import { attachDiffDetails, buildStructuredDiff, renderStructuredDiff, textSnapshot } from "../tool-renderer/diff.js";
import { createEditRenderers, createWriteRenderers } from "../tool-renderer/tools.js";
import { useWorld } from "./helpers/world.js";

const world = useWorld();
const previousColumns = process.env.COLUMNS;
afterEach(() => {
	if (previousColumns === undefined) delete process.env.COLUMNS;
	else process.env.COLUMNS = previousColumns;
});
const theme = {
	bg(_token: string, text: string) { return text; },
	bold(text: string) { return text; },
	fg(_token: string, text: string) { return text; },
};

const shortLines = Array.from({ length: 6 }, (_, index) => `const kept${index} = ${index};`);
const longLine = `const value = [${Array.from({ length: 40 }, (_, index) => `"item-${index}"`).join(",   ")}]; // TAIL`;

test("expanded unified diff preserves a changed line including spaces across wraps", () => {
	process.env.COLUMNS = "100";
	const diff = buildStructuredDiff("", longLine);
	const render = (expanded: boolean) => stripAnsi(renderStructuredDiff(diff, theme, expanded, world().cwd, null));
	const collapsed = render(false);
	const expanded = render(true);
	const rows = expanded.split("\n");
	const bodies = rows.slice(1, -1).map((row) => row.slice(10, -2));

	expect(bodies.join("").trimEnd()).toBe(longLine);
	expect(rows.slice(2, -1).every((row) => row.slice(2, 10) === "        ")).toBe(true);
	expect(rows.every((row) => visibleWidth(row) === 99)).toBe(true);
	expect(collapsed).not.toContain("TAIL");
	expect(collapsed.split("\n")).toHaveLength(3);
});

test("expanded split diff wraps unequal sides with blank gutters and aligned columns", () => {
	process.env.COLUMNS = "180";
	const before = [...shortLines.slice(0, 3), longLine, ...shortLines.slice(3)].join("\n");
	const replacement = `${longLine} ${"extra ".repeat(25)}NEW_TAIL`;
	const after = [...shortLines.slice(0, 3), replacement, ...shortLines.slice(3)].join("\n");
	const rows = stripAnsi(renderStructuredDiff(buildStructuredDiff(before, after), theme, true, world().cwd, null)).split("\n");

	expect(rows[0]![89]).toBe("┬");
	expect(rows.every((row) => visibleWidth(row) === 179)).toBe(true);
	expect(rows.slice(1, -1).every((row) => row[89] === "│")).toBe(true);
	const changedRows = rows.slice(4, -4);
	for (const [start, end, expected] of [[2, 88, longLine], [91, 177, replacement]] as const) {
		const halves = changedRows.map((row) => row.slice(start, end));
		expect(halves.slice(1).every((half) => half.slice(0, 5) === "     ")).toBe(true);
		expect(halves.map((half) => half.slice(5)).join("").trimEnd()).toBe(expected);
	}
});

for (const operation of ["addition", "deletion"] as const) {
	test(`expanded split ${operation} keeps its missing side blank on every continuation`, () => {
		process.env.COLUMNS = "180";
		const unchanged = shortLines.join("\n");
		const changed = [...shortLines.slice(0, 3), longLine, ...shortLines.slice(3)].join("\n");
		const diff = operation === "addition" ? buildStructuredDiff(unchanged, changed) : buildStructuredDiff(changed, unchanged);
		const rows = stripAnsi(renderStructuredDiff(diff, theme, true, world().cwd, null)).split("\n");
		expect(rows[0]![89]).toBe("┬");
		const changedRows = rows.slice(4, -4);
		const emptyStart = operation === "addition" ? 1 : 90;
		const bodyStart = operation === "addition" ? 96 : 7;
		expect(changedRows.every((row) => row.slice(emptyStart, emptyStart + 88) === " ".repeat(88))).toBe(true);
		expect(changedRows.map((row) => row.slice(bodyStart, bodyStart + 81)).join("").trimEnd()).toBe(longLine);
	});
}

for (const columns of [40, 100, 180]) {
	test(`expanded wide graphemes stay complete and inside the frame at ${columns} columns`, () => {
		process.env.COLUMNS = String(columns);
		const content = `漢字😀é${"漢字😀é".repeat(40)}END`;
		const rows = stripAnsi(renderStructuredDiff(buildStructuredDiff("", content), theme, true, world().cwd, null)).split("\n");
		expect(rows.every((row) => visibleWidth(row) === Math.max(40, columns - 1))).toBe(true);
		expect(rows.slice(1, -1).map((row) => row.slice(10, -2).trimEnd()).join("")).toBe(content);
	});
}

test("expanded source-row limits do not cut continuation rows", () => {
	process.env.COLUMNS = "100";
	const diff = buildStructuredDiff("", `${longLine}\nOMITTED`);
	const rendered = stripAnsi(renderStructuredDiff(diff, theme, true, world().cwd, 1));
	expect(rendered).toContain("TAIL");
	expect(rendered).not.toContain("OMITTED");
	expect(rendered.split("\n").slice(-2, -1)[0]).toStartWith("└");
});

test("wrapped syntax-colored cells retain their background and reset before the border", () => {
	process.env.COLUMNS = "100";
	agent.initTheme("dark", false);
	const activeTheme = { ...theme, bg: (_token: string, text: string) => `\x1b[42m${text}\x1b[49m` };
	const content = `const value = "${"x".repeat(240)}";`;
	const highlighted = agent.highlightCode(content, "typescript").join("\n");
	expect(highlighted).not.toBe(content);
	const rows = renderStructuredDiff(buildStructuredDiff("", content), activeTheme, true, world().cwd, null, "demo.ts").split("\n");
	expect(rows.slice(1, -1)).toHaveLength(3);
	for (const row of rows.slice(1, -1)) {
		const lastPadding = row.lastIndexOf(" ");
		expect(row.slice(0, lastPadding + 1)).toContain("\x1b[42m");
		expect(row.lastIndexOf("\x1b[49m")).toBeGreaterThan(lastPadding);
		expect(visibleWidth(row)).toBe(99);
	}
});

for (const foreground of ["38;5;123", "38;2;90;100;110", "38:2::90:100:110"]) {
	test(`wrapped source styling restores bold and ${foreground} on continuation rows`, () => {
		process.env.COLUMNS = "100";
		const content = `\x1b[1;${foreground}m${"x".repeat(240)}\x1b[22;39m`;
		const rows = renderStructuredDiff(buildStructuredDiff("", content), theme, true, world().cwd, null).split("\n");
		expect(rows.slice(2, -1)).toHaveLength(2);
		for (const row of rows.slice(2, -1)) {
			expect(row).toContain(`\x1b[1m\x1b[${foreground}m`);
			expect(visibleWidth(row)).toBe(99);
		}
	});
}

test("wrapping a styled line does not replay its entire ANSI history on every row", () => {
	process.env.COLUMNS = "40";
	const content = "\x1b[31mx\x1b[39m".repeat(4000);
	const rendered = renderStructuredDiff(buildStructuredDiff("", content), theme, true, world().cwd, null);
	expect(rendered.length).toBeLessThan(content.length * 10);
	expect(stripAnsi(rendered).split("\n").slice(1, -1).map((row) => row.slice(10, -2).trimEnd()).join("")).toBe("x".repeat(4000));
});

for (const kind of ["edit", "write"] as const) {
	test(`expanding a native ${kind} result reveals the changed tail without changing the result`, async () => {
		process.env.COLUMNS = "100";
		const { cwd } = world();
		const before = "const value = [];";
		writeFileSync(join(cwd, "demo.ts"), before);
		const args = { path: "demo.ts", content: longLine, edits: [{ oldText: before, newText: longLine }] };
		const native = kind === "edit" ? agent.createEditTool(cwd) : agent.createWriteTool(cwd);
		const result = await native.execute("wrap", args);
		if (kind === "write") attachDiffDetails(result, textSnapshot(before), textSnapshot(longLine), args.path);
		const original = structuredClone(result);
		const renderer = kind === "edit" ? createEditRenderers(cwd) : createWriteRenderers(cwd);
		const renderResult = renderer.renderResult!;
		const context = { args, cwd, state: {} } as Parameters<typeof renderResult>[3];
		const render = (expanded: boolean) => stripAnsi(renderResult(result, { expanded, isPartial: false }, theme as Parameters<typeof renderResult>[2], context).render(100).join("\n"));
		expect(render(false)).not.toContain("TAIL");
		expect(render(true)).toContain("TAIL");
		expect(render(false)).not.toContain("TAIL");
		expect(result).toEqual(original);
	});
}
