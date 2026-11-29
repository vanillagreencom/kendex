import { getProjectDir, normalizeProjectPath } from "cc-session-io";
import { isAbsolute } from "node:path";

// The extension also uses cc-session-io for the project path.
const [checkout, seat, mode] = process.argv.slice(2);
if (!checkout || !seat || !isAbsolute(checkout) || !isAbsolute(seat)) {
	throw new Error("Pass an absolute checkout path and Claude config directory.");
}
const project = getProjectDir(checkout, seat);
const result = mode === "--legacy-cwd" ? { project, legacyCwd: normalizeProjectPath(checkout) } : project;
process.stdout.write(`${JSON.stringify(result)}\n`);
