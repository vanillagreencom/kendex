import type { ExtensionAPI, ProviderModelConfig } from "@earendil-works/pi-coding-agent";
import { writeFileSync } from "node:fs";

type Failure = "project-trusted" | "model-unavailable" | "credential-unavailable" | "endpoint-unusable";
type Reply =
  | { status: "none" }
  | { status: "unsupported-oauth"; provider: string }
  | { status: "refused"; cause: Failure }
  | { status: "projected"; provider: string; access: string; endpoint: string; models: ProviderModelConfig[] };

export default function (pi: ExtensionAPI) {
  const reply = process.env.KENDEX_PI_SIGN_IN_REPLY;
  const candidates = process.env.KENDEX_PI_SIGN_IN_PROVIDERS?.split(",") ?? [];
  const unsupported: string[] = JSON.parse(process.env.KENDEX_PI_SIGN_IN_OTHER_OAUTH ?? "[]");
  const required = process.env.KENDEX_PI_SIGN_IN_REQUIRED_PROVIDER;
  if (!reply) throw new Error("Pi sign-in reply path is missing");
  const publish = (result: Reply) => writeFileSync(reply, JSON.stringify(result), { flag: "wx", mode: 0o600 });

  pi.on("session_start", async (_event, ctx) => {
    if (ctx.isProjectTrusted()) {
      publish({ status: "refused", cause: "project-trusted" });
      return;
    }
    const selected = ctx.model;
    if (required && selected?.provider !== required) {
      publish({ status: "refused", cause: "model-unavailable" });
      return;
    }
    if (selected && unsupported.includes(selected.provider)) {
      publish({ status: "unsupported-oauth", provider: selected.provider });
      return;
    }
    if (!selected || !candidates.includes(selected.provider)) {
      publish({ status: "none" });
      return;
    }

    const provider = selected.provider;
    const registry = ctx.modelRegistry;
    let result: Reply;
    try {
      // Resolving through Pi awaits its native credential-store mutation.
      const auth = (await registry.getProviderAuth(provider))?.auth;
      const endpoint = auth?.baseUrl ?? registry.getProvider(provider)?.baseUrl;
      if (!auth?.apiKey) {
        result = { status: "refused", cause: "credential-unavailable" };
      } else if (!endpoint || !trustedEndpoint(endpoint)) {
        result = { status: "refused", cause: "endpoint-unusable" };
      } else {
        const models: ProviderModelConfig[] = [];
        for (const type of ["chat", "image", "classifier"] as const) {
          for (const { headers: _headers, ...model } of await registry.getAvailableOfType(type, provider)) {
            models.push({ ...model, baseUrl: auth.baseUrl ?? model.baseUrl });
          }
        }
        if (!models.some((model) => (!model.type || model.type === "chat") && model.id === selected.id)) {
          result = { status: "refused", cause: "model-unavailable" };
        } else if (models.some((model) => !model.baseUrl || !trustedEndpoint(model.baseUrl))) {
          result = { status: "refused", cause: "endpoint-unusable" };
        } else {
          result = { status: "projected", provider, access: auth.apiKey, endpoint, models };
        }
      }
    } catch {
      // Pi errors can carry provider output. Send only the refusal category.
      result = { status: "refused", cause: "credential-unavailable" };
    }
    publish(result);
  });
}

function trustedEndpoint(value: string): boolean {
  const url = URL.parse(value);
  return !!url && url.protocol === "https:" && !url.username && !url.password && !url.search && !url.hash;
}
