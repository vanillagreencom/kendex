import { expect, test } from "bun:test";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { clearPackageConfigCache } from "../extensions/package-config.ts";
import { configuredSessionDir } from "../extensions/settings.ts";
import { sessionFixture } from "./lib/session-fixture.ts";

test("resolves a relative Pi home sessionDir from the checkout", () => {
	const root = sessionFixture();
	const cwd = join(root, "checkout");
	const piHome = join(root, "pi-home");
	mkdirSync(cwd);
	mkdirSync(piHome);
	writeFileSync(join(piHome, "settings.json"), JSON.stringify({ sessionDir: "sessions" }));

	const previousPiHome = process.env.PI_CODING_AGENT_DIR;
	const previousSessionDir = process.env.PI_CODING_AGENT_SESSION_DIR;
	process.env.PI_CODING_AGENT_DIR = piHome;
	delete process.env.PI_CODING_AGENT_SESSION_DIR;
	clearPackageConfigCache();
	try {
		expect(configuredSessionDir(cwd)).toBe(join(cwd, "sessions"));
	} finally {
		if (previousPiHome === undefined) delete process.env.PI_CODING_AGENT_DIR;
		else process.env.PI_CODING_AGENT_DIR = previousPiHome;
		if (previousSessionDir === undefined) delete process.env.PI_CODING_AGENT_SESSION_DIR;
		else process.env.PI_CODING_AGENT_SESSION_DIR = previousSessionDir;
		clearPackageConfigCache();
	}
});
