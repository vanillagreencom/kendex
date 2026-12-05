import assert from "node:assert/strict";
import test from "node:test";
import { buildHeaders } from "../src/background-image-generation.js";
import { commandWorld } from "./helpers/image-command.js";

const token = `header.${Buffer.from(JSON.stringify({ "https://api.openai.com/auth": { chatgpt_account_id: "acct-1" } })).toString("base64")}.signature`;
const rows: Array<{ name: string; model: Record<string, string>; overrides: Record<string, string | null>; expected: Record<string, string | null> }> = [
	{ name: "nullable overrides", model: { "x-inherited": "keep", "x-dropped": "stale" }, overrides: { "x-dropped": null, "x-added": "value" }, expected: { "x-dropped": null, "x-inherited": "keep", "x-added": "value" } },
	{ name: "pinned request headers", model: { "chatgpt-account-id": "acct-model" }, overrides: { Authorization: null, "ChatGPT-Account-ID": null, originator: null, "content-type": null }, expected: { authorization: `Bearer ${token}`, "chatgpt-account-id": "acct-1", originator: "pi", "content-type": "application/json" } },
];
for (const row of rows) {
	test(`image request headers: ${row.name}`, () => {
		const headers = buildHeaders({ headers: row.model } as never, token, row.overrides);
		assert.deepEqual(Object.fromEntries(Object.keys(row.expected).map((key) => [key, headers.get(key)])), row.expected);
	});
}

test("image generation sends the model registry's opaque token and explicit account ID", async (t) => {
	const fixture = commandWorld(t);
	fixture.ctx.modelRegistry.getApiKeyAndHeaders = async () => ({
		ok: true,
		apiKey: "test-image-opaque-token",
		headers: { "ChatGPT-Account-ID": "acct_image" },
	});
	const requests: Headers[] = [];
	t.mock.method(globalThis, "fetch", async (_url: RequestInfo | URL, init?: RequestInit) => {
		requests.push(new Headers(init?.headers));
		return new Response("");
	});

	const settled = fixture.nextMessage();
	await fixture.run("Draw a red apple");
	await settled;

	assert.equal(requests.length, 1);
	assert.equal(requests[0].get("authorization"), "Bearer test-image-opaque-token");
	assert.equal(requests[0].get("chatgpt-account-id"), "acct_image");
});
