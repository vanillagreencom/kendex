import { performance } from "node:perf_hooks";
import { test } from "node:test";
import assert from "node:assert/strict";
import { shouldClarityEscape } from "../extensions/prompt.ts";

	const shouldMatch = [
		"this would force-push and rewrite history",
		"DROP TABLE users",
		"rm -rf the build dir",
		"git reset --hard origin/main",
		"git push --force origin main",
		"git push origin main --force",
		"git  push \n  origin --force",
		"git push origin\n--force",
		"git push a\ngit push --force",
		"that's a destructive operation",
		"this is an irreversible migration",
	];
	// User prompts that contain soft signals must stay quiet.
	const shouldNotMatch = [
		"refactor the parser to use the new API",
		"add a unit test for the queue",
		"format the table output",
		"please confirm the version bumped",
		"delete the old log entries",
		"please review for security vulnerabilities",
		"is this a credential exposure?",
		"can you clarify the trade-off",
		"I'm confused about the data flow",
		"the spec is ambiguous",
		"Can you explain to me more about what 507 is about? We dont need to measure performance on non consumer surfaces (dev dashboard, etc.) so i'm confused by 1) what this issue is and 2) what the questions are about",
		"I want to audit our code, benchmarking, performance checks, etc. for anything that is unneccisarily measuring non consumer surfaces specifically.",
		"What is --secondary-window about? At some point we will have real secondary windows that are consumer surfaces (for example a chart extracted into its own window) - so does that framing change anything?",
		"Yes.",
		"git push origin main\nthen run it with --force",
		"git push origin main --dry-run",
		"git push a\nb --force\ngit push c",
	];
for (const row of [
	...shouldMatch.map((phrase) => ({ phrase, expected: true })),
	...shouldNotMatch.map((phrase) => ({ phrase, expected: false })),
]) {
	test(`clarity escape ${row.expected}: ${row.phrase}`, () => {
		assert.equal(shouldClarityEscape(row.phrase), row.expected);
	});
}

// Observe the separate force search on both prompts. The repeated commands
// must reuse that result and the line end.
for (const [name, prompt, lineSearches] of [
	["whitespace run after git push", "git push" + " ".repeat(32768), 0],
	["repeated git push on one line", "git push x ".repeat(131072) + "\nthen --force", 1],
] as const) {
	test(`clarity escape on a large prompt: ${name}`, (t) => {
		const exec = RegExp.prototype.exec;
		const indexOf = String.prototype.indexOf;
		let forceReads = 0;
		let lineReads = 0;
		RegExp.prototype.exec = function (this: RegExp, text: string) {
			if (text === prompt && this.source === "\\s--force") forceReads++;
			return exec.call(this, text);
		};
		String.prototype.indexOf = function (this: string, text: string, from?: number) {
			if (text === "\n" && String(this) === prompt) lineReads++;
			return indexOf.call(this, text, from);
		};
		const started = performance.now();
		let answer: boolean;
		try {
			answer = shouldClarityEscape(prompt);
		} finally {
			String.prototype.indexOf = indexOf;
			RegExp.prototype.exec = exec;
		}
		t.diagnostic(`clarity-escape-ms=${(performance.now() - started).toFixed(1)}`);
		assert.equal(answer, false);
		assert.deepEqual({ forceReads, lineReads }, { forceReads: 1, lineReads: lineSearches });
	});
}
