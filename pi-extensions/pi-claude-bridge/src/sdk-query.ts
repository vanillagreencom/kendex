// Shared mutable SDK query factory + its test seam. In its own module so both
// the provider entry (index.ts) and the account host spawn children through
// the same seam — tests swap the factory once and every spawn path honors it.

import { query } from "@anthropic-ai/claude-agent-sdk/core";
import type { SpawnOptions } from "@anthropic-ai/claude-agent-sdk";

export type SdkQueryFactory = typeof query;

// ESM live binding: importers read the CURRENT factory at call time.
export let sdkQueryFactory: SdkQueryFactory = query;

// The SDK resolves its optional platform binary before invoking its public
// spawn hook. Stop at that hook so the preflight never starts a model turn.
export function selectedClaudeSpawn(cwd: string, env: NodeJS.ProcessEnv, executable?: string): SpawnOptions {
	const probeComplete = new Error("Claude executable selected");
	let selected: SpawnOptions | undefined;
	try {
		const probe = query({ prompt: "", options: {
			cwd, env, persistSession: false, pathToClaudeCodeExecutable: executable,
			spawnClaudeCodeProcess(options) {
				selected = options;
				throw probeComplete;
			},
		} });
		probe.close();
	} catch (error) {
		if (error !== probeComplete) throw error;
	}
	if (!selected) throw new Error("Claude Agent SDK did not select a Claude executable.");
	return selected;
}

/** Test seam for exercising the real bridge retry/session orchestration without
 *  spending Claude usage. Production never calls this. */
export function __testSetSdkQueryFactory(factory?: SdkQueryFactory): void {
	sdkQueryFactory = factory ?? query;
}
