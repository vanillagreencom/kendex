import { getClaudeDir, getProjectDir } from "cc-session-io";
import { execFileSync } from "node:child_process";
import { realpathSync } from "node:fs";
import { dirname, isAbsolute, join, relative, sep } from "node:path";

export interface TranscriptGrant {
	checkout: string;
	seat: string;
	project: string;
	physicalProject: string;
	projectKey: string;
	minimumClaudeVersion: string;
	cwd: string;
}

export const PROJECT_NAME_VAR = "CLAUDE_CODE_PROJECT_DIR_NAME";
export const TRANSCRIPT_GRANT_MESSAGE = "Pi Claude needs a transcript grant for this checkout and Claude account. Use a directory in the original checkout and relaunch Pi with the intended Claude account.";

export function transcriptProject(cwd: string, claudeDir: string, projectKey: string): string {
	if (!/^[a-f0-9]{64}$/.test(projectKey)) throw new Error("Invalid Claude project key.");
	return join(dirname(getProjectDir(cwd, claudeDir)), projectKey);
}

// An ordinary Pi process has no checkout grant. A confined process must use
// the account and physical checkout the launcher mounted for this provider.
export function confinedTranscriptGrant(cwd: string, claudeDir = getClaudeDir()): TranscriptGrant | null | undefined {
	if (process.env.AGENT_RUNTIME_CONFINED !== "1") return undefined;
	const protocol = process.env.KENDEX_PI_BRIDGE_TRANSCRIPT_PROTOCOL;
	const encoded = process.env.KENDEX_PI_BRIDGE_TRANSCRIPT_GRANT;
	if (protocol === undefined && encoded === undefined) return undefined;
	if (protocol !== undefined && protocol !== "1") return null;
	if (!isAbsolute(claudeDir)) return null;
	try {
		const grant: Partial<TranscriptGrant> | null = JSON.parse(encoded ?? "null");
		const physicalCwd = realpathSync.native(cwd);
		if (
			typeof grant?.checkout === "string" && belongsToCheckout(physicalCwd, grant.checkout) &&
			typeof grant.seat === "string" && grant.seat === realpathSync.native(claudeDir) &&
			typeof grant.projectKey === "string" &&
			typeof grant.minimumClaudeVersion === "string" && /^\d+\.\d+\.\d+$/.test(grant.minimumClaudeVersion) &&
			grant.project === transcriptProject(grant.checkout, grant.seat, grant.projectKey) &&
			grant.physicalProject === realpathSync.native(grant.project)
		) return { checkout: grant.checkout, seat: grant.seat, project: grant.project, physicalProject: grant.physicalProject, projectKey: grant.projectKey, minimumClaudeVersion: grant.minimumClaudeVersion, cwd: physicalCwd };
	} catch {
		// The launch's grant is unreadable or one of its paths is unavailable.
	}
	return null;
}

function belongsToCheckout(cwd: string, checkout: string): boolean {
	if (cwd === checkout) return true;
	const within = relative(checkout, cwd);
	if (!within || isAbsolute(within) || within === ".." || within.startsWith(`..${sep}`)) return false;
	const env = { ...process.env };
	for (const name of ["GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_CEILING_DIRECTORIES"]) delete env[name];
	const root = execFileSync("git", ["rev-parse", "--show-toplevel"], {
		cwd, env, encoding: "utf8", timeout: 5_000, maxBuffer: 4096, stdio: ["ignore", "pipe", "pipe"],
	}).replace(/\r?\n$/, "");
	return realpathSync.native(root) === checkout;
}
