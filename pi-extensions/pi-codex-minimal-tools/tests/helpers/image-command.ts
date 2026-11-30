import assert from "node:assert/strict";
import { registerBackgroundImageGenerationCommand } from "../../src/background-image-generation.js";
import { environment, world } from "./world.js";

/** The /image-gen command registered on a fake host, with the messages and notices it sends. */
export function commandWorld(t: Parameters<typeof world>[0]) {
	const { cwd, agent } = world(t);
	environment(t, { PI_CODING_AGENT_DIR: agent });
	let command: ((args: string, ctx: unknown) => Promise<void>) | undefined;
	let shutdown: (() => void) | undefined;
	const messages: unknown[] = [];
	const notices: Array<{ message: string; level: string }> = [];
	const statuses: unknown[] = [];
	const waiters: Array<() => void> = [];
	registerBackgroundImageGenerationCommand({
		on(event: string, handler: () => void) { if (event === "session_shutdown") shutdown = handler; },
		registerMessageRenderer() {},
		registerCommand(_name: string, value: { handler: typeof command }) { command = value.handler; },
		sendMessage(message: unknown) {
			messages.push(message);
			for (const resolve of waiters.splice(0)) resolve();
		},
	} as never);
	assert.ok(command); assert.ok(shutdown);
	t.after(() => shutdown!());
	const payload = Buffer.from(JSON.stringify({ "https://api.openai.com/auth": { chatgpt_account_id: "acct_test" } })).toString("base64");
	const auth = { ok: true, apiKey: `header.${payload}.signature`, headers: {} };
	const ctx = {
		cwd, model: { provider: "openai-codex", id: "gpt-5.4", input: ["text", "image"] },
		modelRegistry: { getApiKeyAndHeaders: async () => auth },
		ui: {
			notify(message: string, level: string) { notices.push({ message, level }); },
			setStatus(_key: string, value: unknown) { statuses.push(value); },
			setWidget() {},
		},
	};
	/** Resolves when the command sends its next message, a finished job's result or failure. */
	const nextMessage = () => new Promise<void>((resolve) => { waiters.push(resolve); });
	return { run: (prompt: string) => command!(prompt, ctx), shutdown, messages, notices, statuses, ctx, auth, nextMessage };
}
