import { copyFileSync } from "node:fs";

const bundle = new URL("../bundle/transcript-path.js", import.meta.url);
const runtime = new URL("../../../skills/agent-runtime/runtime/src/pi-claude-transcript-path.mjs", import.meta.url);
copyFileSync(bundle, runtime);
