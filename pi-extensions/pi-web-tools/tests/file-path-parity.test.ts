import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { createFauxCore, fauxAssistantMessage, fauxText, fauxToolCall } from "@earendil-works/pi-ai";
import { createAgentSession, DefaultResourceLoader, SessionManager, SettingsManager, VERSION, type ExtensionFactory } from "@earendil-works/pi-coding-agent";
import { clearPackageConfigCache } from "../src/package-config.js";
import { isolateEnvironment, settingsEnvironment, tempDir } from "./fixtures.js";

test("native Pi path spelling selects the literal at-sign fetch and research files", async (t) => {
	isolateEnvironment(t, settingsEnvironment);
	const cwd = tempDir(t);
	const agentDir = join(cwd, "agent");
	mkdirSync(agentDir);
	process.env.PI_CODING_AGENT_DIR = agentDir;
	process.env.EXA_API_KEY = "fixture-key";
	clearPackageConfigCache();
	writeFileSync(join(agentDir, "settings.json"), JSON.stringify({
		kendex: { extensionManager: { config: { "@vanillagreen/pi-web-tools": { exaDeepResearchEnabled: true, "pdfOcr.enabled": false } } } },
	}));
	for (const [dir, marker] of [["@docs", "intended"], ["docs", "decoy"]] as const) {
		mkdirSync(join(cwd, dir));
		writeFileSync(join(cwd, dir, "page.pdf"), `%PDF-1.4\nBT (${marker} PDF) Tj ET\n`);
		writeFileSync(join(cwd, dir, "query.txt"), `${marker} research question`);
		writeFileSync(join(cwd, dir, "context.md"), `${marker} explicit context`);
		writeFileSync(join(cwd, dir, "glob-one.md"), `${marker} wildcard context`);
		writeFileSync(join(cwd, dir, "exact.md"), `${marker} exact context`);
	}
	const [major, minor] = VERSION.split(".").map(Number);
	const prefix = major === 0 || (major === 1 && minor! < 11) ? "@@docs" : "@docs";
	const requests: { query: string; systemPrompt: string }[] = [];
	t.mock.method(globalThis, "fetch", async (url: string, init: RequestInit) => {
		assert.equal(new URL(url).hostname, "api.exa.ai");
		requests.push(JSON.parse(String(init.body)));
		return new Response(JSON.stringify({ answer: "Fixture answer", results: [] }));
	});
	const provider = "file-path-fixture";
	const core = createFauxCore({ api: provider, provider, models: [{ id: "scripted", contextWindow: 20_000, maxTokens: 1000 }] });
	const calls = [
		fauxToolCall("web_fetch", { filePath: `${prefix}/page.pdf`, provider: "http" }),
		fauxToolCall("web_research", { queryFile: `${prefix}/query.txt`, contextFiles: [`${prefix}/context.md`],
			contextGlob: `${prefix}/glob-*.md`, outputPath: `${prefix}/report.md`, rawOutputPath: `${prefix}/report.raw.json` }),
		fauxToolCall("web_research", { query: "Exact context", contextGlob: `${prefix}/exact.md` }),
	];
	core.setResponses(calls.flatMap((call) => [fauxAssistantMessage([call], { stopReason: "toolUse" }), fauxAssistantMessage([fauxText("done")])]));
	const register: ExtensionFactory = (pi) => {
		pi.registerProvider(provider, {
			api: core.api as never, baseUrl: "http://fixture.invalid", apiKey: "unused", streamSimple: core.streamSimple as never,
			models: [{ id: "scripted", name: "Scripted", reasoning: false, input: ["text"], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 20_000, maxTokens: 1000 }],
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
		for (const call of calls) await session.prompt(`Run ${call.name}.`);
		const results = session.messages.filter((message) => message.role === "toolResult");
		assert.deepEqual(results.map(({ toolName, isError }) => [toolName, isError]), [["web_fetch", false], ["web_research", false], ["web_research", false]]);
		const fetched = results[0]!.content.filter((part) => part.type === "text").map((part) => part.text).join("\n");
		assert.match(fetched, /intended PDF/);
		assert.equal(requests[0]?.query, "intended research question");
		assert.match(requests[0]?.systemPrompt ?? "", /intended explicit context/);
		assert.match(requests[0]?.systemPrompt ?? "", /intended wildcard context/);
		assert.match(requests[1]?.systemPrompt ?? "", /intended exact context/);
		assert.match(readFileSync(join(cwd, "@docs/report.md"), "utf8"), /Fixture answer/);
		assert.equal(JSON.parse(readFileSync(join(cwd, "@docs/report.raw.json"), "utf8")).raw.answer, "Fixture answer");
		assert.throws(() => readFileSync(join(cwd, "docs/report.md")), { code: "ENOENT" });
		assert.throws(() => readFileSync(join(cwd, "docs/report.raw.json")), { code: "ENOENT" });
	} finally {
		await session.extensionRunner.emit({ type: "session_shutdown", reason: "quit" });
		session.dispose();
	}
});
