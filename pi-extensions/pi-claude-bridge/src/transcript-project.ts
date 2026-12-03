import { getClaudeDir, getProjectDir } from "cc-session-io";
import { realpathSync } from "node:fs";
import { dirname, isAbsolute, join } from "node:path";

export interface TranscriptGrant {
	checkout: string;
	seat: string;
	project: string;
	physicalProject: string;
	projectKey: string;
}

export const PROJECT_NAME_VAR = "CLAUDE_CODE_PROJECT_DIR_NAME";
export const TRANSCRIPT_GRANT_MESSAGE = "Pi Claude needs a transcript grant for this checkout and Claude account. Relaunch Pi with the intended Claude account.";

export function transcriptProject(cwd: string, claudeDir: string, projectKey: string): string {
	if (!/^[a-f0-9]{64}$/.test(projectKey)) throw new Error("Invalid Claude project key.");
	return join(dirname(getProjectDir(cwd, claudeDir)), projectKey);
}

// An ordinary Pi process has no checkout grant. A confined process must use
// the account and physical checkout the launcher mounted for this provider.
export function confinedTranscriptGrant(cwd: string, claudeDir = getClaudeDir()): TranscriptGrant | null | undefined {
	if (process.env.AGENT_RUNTIME_CONFINED !== "1") return undefined;
	if (!isAbsolute(claudeDir)) return null;
	try {
		const grant: Partial<TranscriptGrant> | null = JSON.parse(process.env.KENDEX_PI_BRIDGE_TRANSCRIPT_GRANT ?? "null");
		if (
			typeof grant?.checkout === "string" && grant.checkout === realpathSync.native(cwd) &&
			typeof grant.seat === "string" && grant.seat === realpathSync.native(claudeDir) &&
			typeof grant.projectKey === "string" &&
			grant.project === transcriptProject(grant.checkout, grant.seat, grant.projectKey) &&
			grant.physicalProject === realpathSync.native(grant.project)
		) return { checkout: grant.checkout, seat: grant.seat, project: grant.project, physicalProject: grant.physicalProject, projectKey: grant.projectKey };
	} catch {
		// The launch's grant is unreadable or one of its paths is unavailable.
	}
	return null;
}
