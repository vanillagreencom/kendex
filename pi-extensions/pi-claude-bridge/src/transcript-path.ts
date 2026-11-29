import { getClaudeDir, getProjectDir } from "cc-session-io";
import { realpathSync } from "node:fs";
import { basename, isAbsolute } from "node:path";

export { createSession, deleteSession, getClaudeDir, getProjectDir, openSession, repairToolPairing } from "cc-session-io";

interface TranscriptGrant {
	checkout: string;
	seat: string;
	project: string;
}

export const TRANSCRIPT_GRANT_MESSAGE = "Pi Claude needs a transcript grant for this checkout and Claude account. Relaunch Pi with the intended Claude account.";

/** Undefined for ordinary Pi, null when the confined launch cannot use this pair. */
export function confinedTranscriptGrant(cwd: string, claudeDir = getClaudeDir()): TranscriptGrant | null | undefined {
	if (process.env.AGENT_RUNTIME_CONFINED !== "1") return undefined;
	if (!isAbsolute(claudeDir)) return null;
	try {
		const grant: Partial<TranscriptGrant> | null = JSON.parse(process.env.KENDEX_PI_BRIDGE_TRANSCRIPT_GRANT ?? "null");
		const projectOverride = process.env.CLAUDE_CODE_PROJECT_DIR_NAME;
		if (
			typeof grant?.checkout === "string" && grant.checkout === realpathSync.native(cwd) &&
			typeof grant.seat === "string" && grant.seat === realpathSync.native(claudeDir) &&
			grant.project === getProjectDir(grant.checkout, grant.seat) &&
			grant.project === realpathSync.native(grant.project) &&
			(!projectOverride || projectOverride === basename(grant.project))
		) return { checkout: grant.checkout, seat: grant.seat, project: grant.project };
	} catch {
		// The launch's grant is unreadable or one of its paths is unavailable.
	}
	return null;
}

// The extension and the standalone command bundle this same locked resolver.
if (import.meta.main && basename(import.meta.filename) === "transcript-path.js") {
	const [checkout, seat] = process.argv.slice(2);
	if (!checkout || !seat || !isAbsolute(checkout) || !isAbsolute(seat)) {
		throw new Error("Pass an absolute checkout path and Claude config directory.");
	}
	process.stdout.write(`${JSON.stringify(getProjectDir(checkout, seat))}\n`);
}
