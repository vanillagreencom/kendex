import type { ExtensionAPI, ProviderModelConfig } from "@earendil-works/pi-coding-agent";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

interface Projection {
  provider: "openai-codex" | "github-copilot";
  endpoint: string;
  models: ProviderModelConfig[];
}

export default function (pi: ExtensionAPI) {
  const backing = dirname(fileURLToPath(import.meta.url));
  const projection: Projection = JSON.parse(readFileSync(join(backing, "provider.json"), "utf8"));
  const bearer = join(backing, "access");
  // A single-quoted shell word preserves the path on each request.
  const quoted = "'" + bearer.replaceAll("'", "'\\''") + "'";
  pi.registerProvider(projection.provider, {
    baseUrl: projection.endpoint,
    apiKey: "!cat -- " + quoted,
    models: projection.models,
  });
}
