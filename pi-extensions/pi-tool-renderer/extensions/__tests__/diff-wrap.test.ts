import { afterEach, expect, test } from "bun:test";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import * as agent from "@earendil-works/pi-coding-agent";
import { stripAnsi, visibleWidth } from "../tool-renderer/ansi.js";
import { attachDiffDetails, buildStructuredDiff, readDiffSnapshot, renderStructuredDiff, textSnapshot } from "../tool-renderer/diff.js";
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

const nativeCases = [
	["edit", 100, "unified"],
	["write", 100, "unified"],
	["edit", 180, "split"],
	["write", 180, "split"],
] as const;

for (const [kind, columns, layout] of nativeCases) {
	test(`expanded native ${kind} wraps in the ${layout} diff at ${columns} columns`, async () => {
		process.env.COLUMNS = String(columns);
		const { cwd } = world();
		const oldLine = "const value = [];";
		// Short context around the replacement keeps the native diff eligible for split view.
		const fileWith = (line: string) => [...shortLines.slice(0, 3), line, ...shortLines.slice(3)].join("\n") + "\n";
		const args = { path: "demo.ts", content: fileWith(longLine), edits: [{ oldText: oldLine, newText: longLine }] };
		writeFileSync(join(cwd, args.path), fileWith(oldLine));
		const before = kind === "write" ? await readDiffSnapshot(args.path, cwd) : undefined;
		const native = kind === "edit" ? agent.createEditTool(cwd) : agent.createWriteTool(cwd);
		const result = await native.execute("wrap", args);
		if (before) attachDiffDetails(result, before, textSnapshot(args.content), args.path);
		const original = structuredClone(result);
		const renderer = kind === "edit" ? createEditRenderers(cwd) : createWriteRenderers(cwd);
		const renderResult = renderer.renderResult!;
		const context = { args, cwd, state: {} } as Parameters<typeof renderResult>[3];
		const render = (expanded: boolean) => renderResult(result, { expanded, isPartial: false }, theme as Parameters<typeof renderResult>[2], context)
			.render(columns).map(stripAnsi);
		const [collapsedSummary, collapsedRule, ...collapsedRows] = render(false);
		const [expandedSummary, expandedRule, ...expandedRows] = render(true);
		const split = layout === "split";
		const addedRow = split ? 3 : 4;
		const gutterStart = split ? 91 : 2;
		const bodyStart = split ? 96 : 10;
		for (const rule of [collapsedRule, expandedRule]) {
			expect(rule?.[89]).toBe(split ? "┬" : "─");
			expect(rule?.length).toBe(columns - 1);
		}
		expect(expandedSummary).toBe(collapsedSummary);
		expect(collapsedRows[addedRow]!.slice(gutterStart, bodyStart)).toBe(split ? " 4 + " : "    4 + ");
		expect(collapsedRows.join("\n")).not.toContain("TAIL");
		const changedRows = expandedRows.slice(addedRow, -4);
		expect(changedRows.map((row) => row.slice(bodyStart, -2)).join("").trimEnd()).toBe(longLine);
		expect(changedRows[0]!.slice(gutterStart, bodyStart)).toBe(split ? " 4 + " : "    4 + ");
		for (const row of changedRows.slice(1)) {
			expect(row.slice(gutterStart, bodyStart)).toBe(" ".repeat(bodyStart - gutterStart));
			if (split) expect(row.slice(1, 89)).toBe(" ".repeat(88));
		}
		for (const row of expandedRows.slice(0, -1)) {
			expect(visibleWidth(row)).toBe(columns - 1);
			expect(row.at(-1)).toBe("│");
			if (split) expect(row[89]).toBe("│");
		}
		expect(render(false)).toEqual([collapsedSummary, collapsedRule, ...collapsedRows]);
		expect(result).toEqual(original);
	});
}

for (const [columns, codeWidth, dividerColumn] of [[100, 87, null], [180, 81, 89]] as const) {
	test(`expanded native edit keeps styled keycaps inside the frame at ${columns} columns`, async () => {
		process.env.COLUMNS = String(columns);
		agent.initTheme("dark", false);
		const { cwd } = world();
		// Leave one cell at the end of the second code row for a two-cell grapheme.
		const prefix = `${"x".repeat(codeWidth * 2 - 2)} `;
		const oldText = `${prefix}1️⃣ tail`;
		const newText = `${prefix}2️⃣ tail`;
		const args = { path: "keycap.txt", edits: [{ oldText, newText }] };
		writeFileSync(join(cwd, args.path), [...shortLines.slice(0, 3), oldText, ...shortLines.slice(3)].join("\n") + "\n");
		const result = await agent.createEditTool(cwd).execute("keycap", args);
		const ui = { requestRender() {} } as ConstructorParameters<typeof agent.ToolExecutionComponent>[5];
		const component = new agent.ToolExecutionComponent("edit", "keycap", args, {}, createEditRenderers(cwd), ui, cwd);
		component.setArgsComplete();
		component.markExecutionStarted();
		component.updateResult({ ...result, isError: false });

		const renderFrame = (expanded: boolean) => {
			component.setExpanded(expanded);
			const rows = component.render(columns);
			const start = rows.findIndex((row) => stripAnsi(row).startsWith("┌"));
			expect(start).toBeGreaterThanOrEqual(0);
			return rows.slice(start);
		};
		const collapsed = renderFrame(false).map(stripAnsi);
		expect(collapsed.join("\n")).not.toContain(" tail");
		expect(collapsed.every((row) => visibleWidth(row) === columns - 1)).toBe(true);

		const expanded = renderFrame(true);
		const frame = expanded.map(stripAnsi);
		expect(frame.map(visibleWidth)).toEqual(frame.map(() => columns - 1));
		expect(frame.at(-1)).toMatch(/^└.*┘$/);
		const cells = frame.slice(1, -1).flatMap((row) => {
			expect(row).toMatch(/^│.*│$/);
			if (dividerColumn === null) return [row.slice(2, -2)];
			const divider = row.indexOf("│", 1);
			expect(visibleWidth(row.slice(0, divider))).toBe(dividerColumn);
			return [row.slice(2, divider - 1), row.slice(divider + 2, -2)];
		});
		const gutter = " ".repeat(dividerColumn === null ? 8 : 5);
		for (const keycap of ["1️⃣", "2️⃣"]) {
			expect(cells.some((cell) => cell.startsWith(`${gutter}${keycap} tail`))).toBe(true);
		}
		// The native word highlight changes style between the digit and its suffix.
		expect(expanded.join("\n")).toMatch(/2(?:\x1b\[[0-9;:]*m)+\uFE0F\u20E3/);
	});
}
