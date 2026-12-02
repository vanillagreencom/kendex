import assert from "node:assert/strict";
import { performance } from "node:perf_hooks";
import test, { type TestContext } from "node:test";
import { IMAGE_SAVE_DISPLAY_MESSAGE_TYPE } from "../src/provider-shim.js";
import { commandWorld } from "./helpers/image-command.js";
import { completedEvent, providerWorld, runCodexProvider } from "./helpers/provider.js";

/* Both Codex SSE readers, the provider shim's and /image-gen's, read an event in time
 * linear in its size, as pi-ai 1.6.1's SseDecoder does. A reader that rescans its buffer
 * on every chunk takes seconds for one 2 MB event in 1 KB chunks (2,603 ms against Pi's
 * 29 ms in the Pi 1.7.0 audit), while the same event in 256 KB chunks takes tens of
 * milliseconds either way. Report both measurements from the same runner. */

const EVENT_CHARS = 2 * 1024 * 1024;
const FINE_CHUNK = 1024;
const COARSE_CHUNK = 256 * 1024;

/** An SSE response whose body arrives in chunks of `chunkBytes`; `last` ends the last event. */
function chunkedSseResponse(events: readonly unknown[], chunkBytes: number, separator = "\n\n", last = separator): Response {
	const bytes = new TextEncoder().encode(events.map((event) => `data: ${JSON.stringify(event)}`).join(separator) + last);
	let offset = 0;
	const body = new ReadableStream<Uint8Array>({
		pull(controller) {
			if (offset >= bytes.length) return controller.close();
			controller.enqueue(bytes.slice(offset, (offset += chunkBytes)));
		},
	});
	return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
}

async function scanWork(run: () => Promise<void>): Promise<{ milliseconds: number; delimiterCharacters: number }> {
	const indexOf = String.prototype.indexOf;
	let delimiterCharacters = 0;
	String.prototype.indexOf = function (this: string, needle: string, from = 0) {
		// The old decoder searched the retained frame for its blank line on
		// every chunk. Charge the part of the frame offered to each search.
		const match = indexOf.call(this, needle, from);
		if (needle === "\n\n") {
			const text = String(this);
			if (text.startsWith("data:")) {
				delimiterCharacters += match === -1 ? text.length - from : match - from + needle.length;
			}
		}
		return match;
	};
	const start = performance.now();
	try {
		await run();
		return { milliseconds: performance.now() - start, delimiterCharacters };
	} finally {
		String.prototype.indexOf = indexOf;
	}
}

/** Report fine- and coarse-chunk wall time while checking the same event in both cases. */
async function measureChunkReads(t: TestContext, read: (chunkBytes: number) => Promise<void>): Promise<void> {
	await read(COARSE_CHUNK);
	const coarse = await scanWork(() => read(COARSE_CHUNK));
	const fine = await scanWork(() => read(FINE_CHUNK));
	t.diagnostic(`SSE event work for ${EVENT_CHARS} characters: ${JSON.stringify({ fine, coarse })}`);
	// Allow whole-frame framing and the test's smaller companion events.
	// Repeated searches across a growing 2 MiB frame exceed this cap.
	assert.ok(fine.delimiterCharacters <= 4 * EVENT_CHARS, `blank-line searches examined ${fine.delimiterCharacters} characters`);
}

const largeText = "x".repeat(EVENT_CHARS);

test("the provider shim reads a 2 MB SSE event at both chunk widths", async (t) => {
	providerWorld(t);
	await measureChunkReads(t, async (chunkBytes) => {
		const events = [
			{ type: "response.created", response: { id: "resp_large" } },
			{ type: "response.output_item.added", output_index: 0, item: { type: "message", id: "msg_large" } },
			{ type: "response.output_text.delta", output_index: 0, content_index: 0, delta: largeText },
			{ type: "response.output_item.done", output_index: 0, item: { type: "message", id: "msg_large", content: [{ type: "output_text", text: largeText }] } },
			{ ...completedEvent, response: { ...completedEvent.response, id: "resp_large" } },
		];
		globalThis.fetch = (async () => chunkedSseResponse(events, chunkBytes)) as typeof fetch;
		const result = await runCodexProvider();
		assert.equal(result.stopReason, "stop", result.errorMessage);
		const text = result.content.find((block) => block.type === "text");
		assert.equal(text?.type === "text" ? text.text.length : undefined, EVENT_CHARS);
	});
});

/** An /image-gen command whose Codex response `respond` gives; `generate` returns the message its job sends. */
function imageCommand(t: TestContext, respond: () => Response) {
	const fixture = commandWorld(t);
	t.mock.method(globalThis, "fetch", async () => respond());
	return async (): Promise<{ customType?: string; content?: unknown }> => {
		const sent = fixture.nextMessage();
		await fixture.run("An image");
		await sent;
		return fixture.messages.at(-1) as { customType?: string; content?: unknown };
	};
}

// The image arrives only in the last event, so a reader that drops that event saves nothing.
const imageEvents = (result: string) => [
	{ type: "response.created", response: { id: "resp_image" } },
	{ type: "response.completed", response: { id: "resp_image", status: "completed", output: [{ type: "image_generation_call", id: "ig_large", result, output_format: "png" }] } },
];

test("/image-gen reads a 2 MB SSE event at both chunk widths", async (t) => {
	const events = imageEvents("A".repeat(EVENT_CHARS));
	let chunkBytes = COARSE_CHUNK;
	const generate = imageCommand(t, () => chunkedSseResponse(events, chunkBytes));
	await measureChunkReads(t, async (size) => {
		chunkBytes = size;
		const message = await generate();
		assert.equal(message.customType, IMAGE_SAVE_DISPLAY_MESSAGE_TYPE, JSON.stringify(message.content));
	});
});

// Lines end with LF, CRLF or CR, and the backend may close the stream right after the
// last event without the blank line that ends it.
for (const row of [
	{ name: "CRLF-framed events", separator: "\r\n\r\n", last: "\r\n\r\n" },
	{ name: "CR-framed events", separator: "\r\r", last: "\r\r" },
	{ name: "a last event without a blank line", separator: "\n\n", last: "" },
]) {
	test(`/image-gen saves the image from ${row.name}`, async (t) => {
		const message = await imageCommand(t, () => chunkedSseResponse(imageEvents("iVBORw0KGgo="), 7, row.separator, row.last))();
		assert.equal(message.customType, IMAGE_SAVE_DISPLAY_MESSAGE_TYPE, JSON.stringify(message.content));
	});
}
