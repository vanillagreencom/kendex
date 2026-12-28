import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { createFauxCore, fauxAssistantMessage, fauxText, fauxToolCall } from "@earendil-works/pi-ai";
import { createAgentSession, DefaultResourceLoader, SessionManager, SettingsManager, VERSION, type ExtensionFactory } from "@earendil-works/pi-coding-agent";
import { environment, world } from "./helpers/world.js";

test("native Pi path spelling opens the literal at-sign image and patches the named file", async (t) => {
	const { cwd, agent: agentDir } = world(t);
	environment(t, { PI_CODING_AGENT_DIR: agentDir });
	writeFileSync(join(agentDir, "settings.json"), JSON.stringify({
		kendex: { extensionManager: { config: { "@vanillagreen/pi-codex-minimal-tools": { viewImage: true } } } },
	}));
	const intended = join(cwd, "@assets");
	const decoy = join(cwd, "assets");
	const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
	for (const dir of [intended, decoy]) {
		mkdirSync(dir);
		writeFileSync(join(dir, "photo.png"), Buffer.from(png, "base64"));
		writeFileSync(join(dir, "note.txt"), "before\n");
	}
	const [major, minor] = VERSION.split(".").map(Number);
	const prefix = major === 0 || (major === 1 && minor! < 11) ? "@@assets" : "@assets";
	const patch = [
		"*** Begin Patch",
		`*** Update File: ${prefix}/note.txt`,
		"@@",
		"-before",
		"+after",
		`*** Add File: ${prefix}/new.txt`,
		"+created",
		"*** End Patch",
	].join("\n");
	const provider = "openai-path-fixture";
	const core = createFauxCore({ api: provider, provider, models: [{ id: "scripted", contextWindow: 20_000, maxTokens: 1000 }] });
	core.setResponses([
		fauxAssistantMessage([fauxToolCall("view_image", { path: `${prefix}/photo.png` })], { stopReason: "toolUse" }),
		fauxAssistantMessage([fauxText("done")]),
		fauxAssistantMessage([fauxToolCall("apply_patch", { input: patch })], { stopReason: "toolUse" }),
		fauxAssistantMessage([fauxText("done")]),
	]);
	const register: ExtensionFactory = (pi) => {
		pi.registerProvider(provider, {
			api: core.api as never, baseUrl: "http://fixture.invalid", apiKey: "unused", streamSimple: core.streamSimple as never,
			models: [{ id: "scripted", name: "Scripted", reasoning: false, input: ["text", "image"], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 20_000, maxTokens: 1000 }],
		});
	};
	const settingsManager = SettingsManager.inMemory({ compaction: { enabled: false } });
	const resourceLoader = new DefaultResourceLoader({
		cwd, agentDir, settingsManager, noExtensions: true, noSkills: true, noPromptTemplates: true, noThemes: true, noContextFiles: true,
		extensionFactories: [register], additionalExtensionPaths: [join(import.meta.dirname, "../src/index.ts")],
	});
	await resourceLoader.reload();
	assert.deepEqual(resourceLoader.getExtensions().errors, []);
	const { session } = await createAgentSession({ cwd, agentDir, settingsManager, resourceLoader, noTools: "builtin", sessionManager: SessionManager.inMemory(cwd) });
	try {
		await session.bindExtensions({});
		const model = session.modelRuntime.getModel(provider, "scripted");
		assert.ok(model);
		await session.setModel(model);
		await session.prompt("Open the image.");
		await session.prompt("Apply the patch.");
		const results = session.messages.filter((message) => message.role === "toolResult");
		assert.deepEqual(results.map(({ toolName, isError }) => [toolName, isError]), [["view_image", false], ["apply_patch", false]]);
		const image = results[0]!;
		assert.ok(image.content.some((part) => part.type === "image"));
		const contents = (dir: string, name: string) => {
			const file = join(dir, name);
			return existsSync(file) ? readFileSync(file, "utf8") : null;
		};
		assert.deepEqual({
			imagePath: (image.details as { absolutePath: string }).absolutePath,
			intendedUpdate: contents(intended, "note.txt"),
			decoyUpdate: contents(decoy, "note.txt"),
			intendedAdd: contents(intended, "new.txt"),
			decoyAdd: contents(decoy, "new.txt"),
		}, {
			imagePath: join(intended, "photo.png"),
			intendedUpdate: "after\n",
			decoyUpdate: "before\n",
			intendedAdd: "created",
			decoyAdd: null,
		});
	} finally {
		await session.extensionRunner.emit({ type: "session_shutdown", reason: "quit" });
		session.dispose();
	}
});
