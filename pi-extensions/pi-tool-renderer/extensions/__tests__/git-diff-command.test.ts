import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { isGitDiffCommand } from "../tool-renderer/text.js";

for (const command of ["git diff", "git --no-pager diff", "git -C repo diff", "env GIT_PAGER=cat git diff", "a && git diff HEAD"]) {
	test(`isGitDiffCommand ${JSON.stringify(command)}`, () => {
		expect(isGitDiffCommand(command)).toBe(true);
	});
}

test("isGitDiffCommand does not backtrack on long option lists", () => {
	// Hung the pi main thread with the old nested `(...)*` option group.
	const command = `git -c a=b ${Array.from({ length: 80 }, (_, i) => `-o v${i}`).join(" ")}`;
	const entry = new URL("../tool-renderer/text.ts", import.meta.url).href;
	const script = `import { isGitDiffCommand } from ${JSON.stringify(entry)}; console.log(isGitDiffCommand(process.argv[1]));`;
	// A parent can stop a wedged regex even when the child never yields.
	const result = spawnSync(process.execPath, ["--no-install", "-e", script, command], { encoding: "utf8", timeout: 30_000, killSignal: "SIGKILL" });
	if (result.error) throw result.error;
	expect(result.status, result.stderr).toBe(0);
	expect(result.stdout.trim()).toBe("false");
});
