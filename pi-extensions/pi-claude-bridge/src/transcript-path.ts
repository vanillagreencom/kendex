import { getProjectDir } from "cc-session-io";
import { isAbsolute } from "node:path";

// The extension also uses cc-session-io for the project path.
const [checkout, seat] = process.argv.slice(2);
if (!checkout || !seat || !isAbsolute(checkout) || !isAbsolute(seat)) {
	throw new Error("Pass an absolute checkout path and Claude config directory.");
}
process.stdout.write(`${JSON.stringify(getProjectDir(checkout, seat))}\n`);
