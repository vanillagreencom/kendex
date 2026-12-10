import { expect, test } from "bun:test";
import { completeSimple } from "../extensions/skills-manager/pi-ai-compat.ts";

for (const row of [
	{
		name: "compat entrypoint fallback", model: {}, context: {}, options: { reasoning: "high" },
		deps: {
			root: {},
			loadCompat: async () => ({
				completeSimple: async (_model: unknown, _context: unknown, options: unknown) => ({
					content: [{ type: "text", text: "generated" }], options,
				}),
			}),
		},
		expected: { content: [{ type: "text", text: "generated" }], options: { reasoning: "high" } },
	},
	{
		name: "legacy root export preference", model: "model", context: "context", options: "options",
		deps: {
			root: { completeSimple: async (...args: unknown[]) => args },
			loadCompat: async () => { throw new Error("unexpected compat import"); },
		},
		expected: ["model", "context", "options"],
	},
]) {
	test(row.name, async () => {
		expect(await completeSimple(row.model, row.context, row.options, row.deps)).toEqual(row.expected);
	});
}
