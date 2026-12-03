import { isAbsolute } from "node:path";
import { transcriptProject } from "./transcript-project.js";

const [checkout, seat, projectKey] = process.argv.slice(2);
if (!checkout || !seat || !projectKey || !isAbsolute(checkout) || !isAbsolute(seat)) {
	throw new Error("Pass an absolute checkout path, Claude config directory and owned project key.");
}
process.stdout.write(`${JSON.stringify(transcriptProject(checkout, seat, projectKey))}\n`);
