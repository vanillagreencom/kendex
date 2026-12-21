// Native provider construction against the host pi-ai namespace.
//
// Bridge 1.x could not register unconditionally: pi's legacy
// ModelRegistry.hasConfiguredAuth() treated the dummy `apiKey: "not-used"` as
// "configured", so the models looked connected while every request failed at
// spawn. 1.x therefore gated register/unregister on real credential presence
// (decideRegistration). The native Provider form inverts that: the provider is
// ALWAYS registered, and `auth.apiKey.check/resolve` report configured-ness
// from the same existence-only probes, so pi itself hides claude-bridge models
// while no Claude credentials are present and shows them when they appear.
//
// What the native form does NOT change (see DEVELOPMENT.md "Provider
// registration"): the process-global primary-instance/stream-guard tokens stay
// (pi's registerNativeProvider is replace-by-id, so an unguarded subagent
// re-registration would still swap in its own streamSimple), and the pre-spawn
// credential fail-fast in streamSimple stays (a mid-session logout must fail
// the turn with an actionable message even if the picker snapshot is stale).
//
// SECURITY: like auth-presence.ts, this module only reports credential
// EXISTENCE. resolve() hands pi the same dummy key the legacy config carried —
// the Claude Code subprocess does its own authentication; pi never needs a
// real secret, so none is read or exposed.

import type { Provider, RefreshModelsContext } from "@earendil-works/pi-ai";
import type { ModelInfo } from "@anthropic-ai/claude-agent-sdk";
import { hasClaudeCredentials } from "./auth-presence.js";
import { PROVIDER_ID } from "./convert.js";
import { debug } from "./debug.js";
import { mergeBridgeModels, type BridgeModelMetadata, type buildModels } from "./models.js";

type AccountModelCheck = "succeeded" | "failed" | "skipped";

export const NATIVE_PROVIDER_UNSUPPORTED_MESSAGE =
	"Claude bridge 4.x requires pi >= 0.86 (native provider API and the transcript prompt/tool helpers). Upgrade the host pi.";

/**
 * Whether the host pi-ai is new enough for this bridge.
 *
 * Named exports carry the floor: `createProvider` arrived in 0.81 with the
 * object-form registerProvider, and `getCurrentTools` / `getCurrentSystemPrompt`
 * in 0.86 with the normalized transcript that now carries the system prompt and
 * the tool declarations. The bridge reads all three through the host namespace
 * rather than a static named import, because the bundle externalizes pi-ai and a
 * named import of a missing export fails module linking — which takes the whole
 * extension down before this check can report anything.
 */
export function supportsNativeProvider(piAi: unknown): boolean {
	const host = piAi as Record<string, unknown> | undefined;
	return ["createProvider", "getCurrentTools", "getCurrentSystemPrompt"].every((name) => typeof host?.[name] === "function");
}

/** Auth source label for pi's status UI, chosen by the same existence-only
 *  probes hasClaudeCredentials uses. Never reads credential contents. */
export function claudeAuthSourceLabel(env: NodeJS.ProcessEnv = process.env): string {
	if (env.CLAUDE_CODE_OAUTH_TOKEN?.trim()) return "CLAUDE_CODE_OAUTH_TOKEN";
	if (env.ANTHROPIC_API_KEY?.trim()) return "ANTHROPIC_API_KEY";
	if (env.ANTHROPIC_AUTH_TOKEN?.trim()) return "ANTHROPIC_AUTH_TOKEN";
	return "Claude Code login";
}

/**
 * Build the Provider object for pi.registerProvider(provider).
 *
 * `piAi` is the HOST's pi-ai namespace (the bundle externalizes it), passed in
 * rather than imported so a pre-0.81 host fails the supportsNativeProvider()
 * check with a clear message instead of crashing module load on a missing
 * named export. `env` is bindable for tests; the credential probes themselves
 * run at check/resolve CALL time, so a login/logout between calls is seen.
 */
export function buildNativeProvider(
	piAi: unknown,
	models: readonly ReturnType<typeof buildModels>[number][],
	streamSimple: (...args: unknown[]) => unknown,
	env: NodeJS.ProcessEnv = process.env,
	// Availability probe. Defaults to direct credential presence; the extension
	// passes a probe that also accepts a companion account-router pool.
	hasCredentials: () => boolean = () => hasClaudeCredentials(env),
	readCatalog?: (signal: AbortSignal) => Promise<{
		live: readonly BridgeModelMetadata[];
		supported: readonly ModelInfo[];
	}>,
): Provider & { readonly accountModelCheck: AccountModelCheck } {
	if (!supportsNativeProvider(piAi)) {
		throw Object.assign(new Error(NATIVE_PROVIDER_UNSUPPORTED_MESSAGE), { code: "CLAUDE_BRIDGE_NATIVE_PROVIDER_UNSUPPORTED" });
	}
	// The legacy config path stamped provider/api/baseUrl onto each model during
	// composition; createProvider passes models through verbatim, so stamp here.
	// Stamps win over any provider field the source model carries — the models
	// come from pi-ai's anthropic registry and must be re-homed under pi-claude.
	const stamp = (entries: typeof models) =>
		entries.map((model) => ({ ...model, api: "claude-bridge", baseUrl: "claude-bridge", provider: PROVIDER_ID }));
	// The Claude Code subprocess router IS the implementation for both stream
	// entry points — there is no raw-API shape to dispatch to.
	const streams = {
		stream: streamSimple,
		streamSimple,
	};
	const probeFailed = Symbol("Claude model probe failed");
	let accountModelCheck: AccountModelCheck = "skipped";
	const provider = (piAi as { createProvider: (input: unknown) => Provider }).createProvider({
		id: PROVIDER_ID,
		name: "Pi Claude",
		baseUrl: "claude-bridge",
		auth: {
			apiKey: {
				name: "Claude Code credentials",
				// check() exists so pi's availability pass never has to call
				// resolve(): both are existence-only, but check is the documented
				// side-effect-free probe.
				check: async () => (hasCredentials() ? { type: "api_key" as const, source: claudeAuthSourceLabel(env) } : undefined),
				resolve: async () => (hasCredentials()
					? { auth: { apiKey: "not-used" }, source: claudeAuthSourceLabel(env) }
					: undefined),
			},
		},
		models: stamp(models),
		fetchModels: readCatalog && (async (context: RefreshModelsContext) => {
			const { live, supported } = await readCatalog(context.signal).catch((error) => {
				debug("model-refresh: Claude model probe failed", error);
				throw probeFailed;
			});
			return stamp(mergeBridgeModels(models, live, supported));
		}),
		api: streams,
	});
	const refreshModels = provider.refreshModels;
	if (refreshModels) {
		// Pi's store is keyed by provider ID. The registering session owns this
		// catalog, so use Pi's generation check without reading or writing an overlay.
		provider.refreshModels = async (context) => {
			if (!context.allowNetwork) {
				await context.publish({ update: () => { accountModelCheck = "skipped"; } });
				return;
			}
			try {
				await refreshModels({
					...context,
					stored: undefined,
					publish: ({ update }) => context.publish({ update: () => {
						update?.();
						accountModelCheck = "succeeded";
					} }),
				});
			} catch (error) {
				if (error !== probeFailed) throw error;
				await context.publish({ update: () => { accountModelCheck = "failed"; } });
			}
		};
	}
	return Object.defineProperty(provider, "accountModelCheck", {
		get: () => accountModelCheck,
	}) as Provider & { readonly accountModelCheck: AccountModelCheck };
}
