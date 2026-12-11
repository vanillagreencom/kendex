import { it, beforeEach, afterEach } from "node:test";
import assert from "node:assert/strict";
import { isPiDispatchable } from "../src/tool-mapping.ts";
import { processAssistantMessage, processStreamEvent, resolveMcpTools } from "../src/index.ts";
import { cancelScheduledToolUseEnd } from "../src/assistant-stream.ts";
import { ctx, resetStack } from "../src/query-state.ts";
import { model, installFakeStream, streamEvent } from "./lib/tool-stream.mjs";

beforeEach(() => resetStack());
afterEach(() => cancelScheduledToolUseEnd(ctx()));

const manifest = new Map([["mcp__custom-tools__read", "read"], ["mcp__custom-tools__grep", "grep"]]);
const dispatch = [
	["bash", manifest, false], ["grep", manifest, false],
	["mcp__filesystem__read_file", manifest, false], ["mcp/filesystem/read_file", manifest, false],
	["mcp/filesystem/read_file", new Map(), false],
	["mcp__custom-tools__grep", manifest, true], ["mcp__custom_tools__grep", manifest, true], ["mcp/custom-tools/grep", manifest, true],
	["mcp__custom-tools__missing", manifest, false],
	["ListMcpResources", manifest, true], ["ListMcpResourcesTool", manifest, true],
	["ReadMcpResource", manifest, true], ["ReadMcpResourceTool", manifest, true], ["Read", new Map(), false],
];
for (const [name, available, expected] of dispatch) it(`dispatches ${name} with ${available.size} manifest entries`, () => { assert.equal(isPiDispatchable(name, available), expected); });

// A tool-less Pi turn: the manifest is the one resolveMcpTools builds for a context with no tools.
for (const route of ["stream", "boundary", "fallback"]) it(`emits no Pi tool call for Claude Code Read in a tool-less turn (${route})`, () => {
	const { customToolNameToPi } = resolveMcpTools({ messages: [] });
	const c = ctx();
	c.resetTurnState(model);
	const events = installFakeStream();
	const call = { type: "tool_use", id: "toolu_read", name: "Read", input: { file_path: "/tmp/notes.md" } };
	if (route === "stream") {
		processStreamEvent(streamEvent({ type: "content_block_start", index: 0, content_block: call }), customToolNameToPi, model);
		processStreamEvent(streamEvent({ type: "content_block_stop", index: 0 }), customToolNameToPi, model);
	} else {
		c.turnSawStreamEvent = route === "boundary";
		processAssistantMessage({ type: "assistant", message: { content: [call] } }, model, customToolNameToPi);
	}
	assert.deepEqual({
		toolCalls: c.turnBlocks.filter((b) => b.type === "toolCall"),
		toolBoundary: c.turnSawToolCall,
		toolIds: c.turnToolCallIds,
		toolEvents: events.filter((e) => e.type.startsWith("toolcall")),
	}, { toolCalls: [], toolBoundary: false, toolIds: [], toolEvents: [] });
});
