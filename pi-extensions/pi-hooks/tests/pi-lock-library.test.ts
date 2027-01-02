import { expect, test } from "bun:test";
import { createRequire } from "node:module";
import { join } from "node:path";
import { getPackageDir } from "@earendil-works/pi-coding-agent";

// The sign-in step finds Pi's lock library from Pi's own package folder, a
// place Pi does not document: skills/agent-runtime/runtime/src/accounts/pi-host-sign-in.ts.
test("Pi's lock library is where the sign-in step looks for it", () => {
	const library = createRequire(join(getPackageDir(), "package.json"))("proper-lockfile");
	expect(typeof library.lock).toBe("function");
});
