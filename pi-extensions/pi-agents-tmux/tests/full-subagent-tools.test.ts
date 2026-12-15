import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import extension from "../extensions/subagent/index.js";
import { PI_SUBAGENT_DEPTH_ENV, setPaneExecCaptureForTests } from "../extensions/subagent/pane.js";
import { paneSessionPath } from "../extensions/subagent/paths.js";
import { setSingleAgentSpawnForTests } from "../extensions/subagent/runner.js";
import { runtimeDirForContext } from "../extensions/subagent/settings.js";
import { readPaneRegistry, writePaneRegistry, writeTaskRegistry } from "../extensions/subagent/tasks.js";
import { createHarness, teardown } from "./extension-fixture.js";
import { bridgeEvent, bridgeStdout, installMockSpawn, withModelFixtureCapture } from "./single-agent-fixture.js";

const fullCalls = [
	{ name: "subagent", args: { agent: "scout", task: "Map files" } },
	{ name: "get_subagent_result", args: { taskId: "pane-task" } },
	{ name: "steer_subagent", args: { agent: "planner", message: "Check the README" } },
	{ name: "stop_subagent", args: { agent: "planner" } },
];
const delegatedCall = { name: "delegate_subagent", args: { agent: "scout", task: "Inspect the project layout" } };

for (const { label, childAgent, refused } of [
	{ label: "root", childAgent: undefined, refused: false },
	{ label: "child", childAgent: "worker", refused: true },
]) {
	test(`full subagent tools dispatch in Pi from a ${label} session`, async () => {
		// The package preload mocks Pi's SDK. Run this row with the real SDK.
		if (process.env.PI_AGENTS_TMUX_REAL_SESSION_TEST !== "1") {
			const run = spawnSync(process.execPath, ["--config=/dev/null", "--no-install", "test", import.meta.path, "--test-name-pattern", `${label} session`], {
				env: { ...process.env, PI_AGENTS_TMUX_REAL_SESSION_TEST: "1", [PI_SUBAGENT_DEPTH_ENV]: childAgent ? "1" : "0" },
				encoding: "utf8", timeout: 10_000,
			});
			if (run.error) throw run.error;
			assert.equal(run.status, 0, run.stderr);
			return;
		}
		const { createFauxCore, fauxAssistantMessage, fauxToolCall } = await import("@earendil-works/pi-ai");
		const { createAgentSession, DefaultResourceLoader, SessionManager, SettingsManager } = await import("@earendil-works/pi-coding-agent");
		const harness = createHarness({ childAgent });
		const { cwd, piUserDir: agentDir } = harness;
		const calls = childAgent ? [...fullCalls, delegatedCall] : fullCalls;
		const model = (pi: ExtensionAPI) => {
			const core = createFauxCore({ api: "agents-test", provider: "agents-test" });
			core.setResponses([
				...calls.map(({ name, args }) => () => fauxAssistantMessage([fauxToolCall(name, args)], { stopReason: "toolUse" })),
				() => fauxAssistantMessage("Done"),
			]);
			pi.registerProvider("agents-test", {
				api: core.api, baseUrl: "http://agents-test.invalid", apiKey: "unused", streamSimple: core.streamSimple,
				models: core.models,
			});
		};
		const commands: string[] = [];
		let sessionFile = "";
		setPaneExecCaptureForTests(withModelFixtureCapture(async (_command, [action]) => {
			commands.push(action);
			const stdout = action === "-lc" ? "/fake/pi-bridge"
				: action === "display-message" ? "%101"
				: action === "list" ? JSON.stringify([{ pid: 101, sessionFile }])
				: "";
			return { code: 0, stdout, stderr: "" };
		}));
		const spawns = installMockSpawn([{ stdout: bridgeStdout([bridgeEvent("message_end", { message: { role: "assistant", content: [{ type: "text", text: "Scout finished" }] } })]) }]);
		try {
			mkdirSync(join(cwd, ".pi/agents"), { recursive: true });
			writeFileSync(join(cwd, ".pi/agents/scout.md"), "---\nname: scout\ndescription: Map files\n---\nMap files.\n");
			if (childAgent) {
				writeFileSync(join(cwd, `.pi/agents/${childAgent}.md`), `---\nname: ${childAgent}\ndescription: Work on the project\nallowed-subagents: scout\n---\nWork on the project.\n`);
			}
			const resourceLoader = new DefaultResourceLoader({
				cwd, agentDir, noExtensions: true, noSkills: true, noPromptTemplates: true, noContextFiles: true,
				extensionFactories: [model, extension],
			});
			await resourceLoader.reload();
			assert.deepEqual(resourceLoader.getExtensions().errors, []);
			const { session } = await createAgentSession({
				cwd, agentDir, resourceLoader, sessionManager: SessionManager.inMemory(cwd),
				settingsManager: SettingsManager.inMemory(), tools: calls.map(({ name }) => name),
			});
			try {
				await session.bindExtensions({});
				const selected = session.modelRuntime.getModels().find((entry) => entry.provider === "agents-test");
				assert.ok(selected);
				await session.setModel(selected);
				const root = runtimeDirForContext(session.extensionRunner.createContext());
				const now = new Date().toISOString();
				sessionFile = paneSessionPath(root, "planner");
				await writePaneRegistry(root, { planner: { agent: "planner", paneId: "%101", sessionFile, cwd, windowName: "planner", promptFile: "", launcherFile: "", startedAt: now } });
				await writeTaskRegistry(root, { "pane-task": { taskId: "pane-task", agent: "planner", task: "Plan", kind: "pane", status: "completed", summary: "Plan ready", createdAt: now } });

				await session.prompt("Run the requested tools.");
				const results = session.messages.filter((message) => message.role === "toolResult");
				assert.deepEqual(results.map(({ toolName, isError }) => [toolName, isError]), calls.map(({ name }) => [name, refused && name !== delegatedCall.name]), JSON.stringify(results));
				assert.equal(spawns.length, 1);
				if (childAgent) {
					assert.ok(spawns[0]?.prompt.includes(delegatedCall.args.task));
					const delegation = results.find(({ toolName }) => toolName === delegatedCall.name);
					assert.deepEqual(delegation?.content, [{ type: "text", text: "Scout finished" }]);
				} else {
					assert.equal(results[1]?.details?.summary, "Plan ready");
				}
				assert.equal(commands.includes("steer"), !refused);
				assert.equal(commands.includes("kill-pane"), !refused);
				assert.equal(Boolean((await readPaneRegistry(root)).planner), refused);
			} finally {
				await session.extensionRunner.emit({ type: "session_shutdown", reason: "quit" });
				session.dispose();
			}
		} finally {
			setSingleAgentSpawnForTests();
			setPaneExecCaptureForTests();
			teardown(harness);
		}
	});
}
