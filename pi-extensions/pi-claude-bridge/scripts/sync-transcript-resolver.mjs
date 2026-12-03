import { copyFileSync } from "node:fs";

const bundle = new URL("../bundle/transcript-path.js", import.meta.url);
for (const root of ["skills", ".agents/skills"]) {
	const runtime = new URL(`../../../${root}/agent-runtime/runtime/src/pi-claude-transcript-path.mjs`, import.meta.url);
	copyFileSync(bundle, runtime);
}
