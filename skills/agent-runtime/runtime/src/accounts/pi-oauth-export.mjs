// The host invokes this with the standing Pi home as its cwd and agent
// directory. stdout is an internal credential pipe to the host effect.
import { readFileSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const CODEX = "openai-codex";
const COPILOT = "github-copilot";
const [bin, selector, codexCommand, copilotCommand] = process.argv.slice(-4);

async function piSdk() {
  // Import the public SDK of the install that the launch will execute.
  for (let dir = dirname(realpathSync(bin)); ; dir = dirname(dir)) {
    let manifest;
    try {
      manifest = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
    if (manifest?.name === "@earendil-works/pi-coding-agent") {
      const entry = manifest.exports?.["."]?.import ?? manifest.main;
      return import(pathToFileURL(join(dir, entry)).href);
    }
    if (dirname(dir) === dir) throw new Error("Pi SDK missing");
  }
}

function modelConfig() {
  let path;
  try {
    path = realpathSync("models.json");
  } catch (error) {
    if (error.code === "ENOENT") return { providers: {} };
    throw error;
  }
  if (path === realpathSync("auth.json")) throw new Error("Models path aliases auth");
  const text = readFileSync(path, "utf8");
  // Pi 1.6's model loader accepts a BOM, line comments, and trailing
  // commas. Keep quoted strings opaque when normalizing its input for JSON.
  const json = text.replace(/^\uFEFF/u, "")
    .replace(/"(?:\\.|[^"\\])*"|\/\/[^\n]*/g, (match) => match.startsWith('"') ? match : "")
    .replace(/"(?:\\.|[^"\\])*"|,(\s*[}\]])/g, (match, end) => end ?? match);
  const config = JSON.parse(json);
  if (!object(config) || !object(config.providers)) throw new Error("Invalid models");
  return config;
}

function object(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function projectProvider(config, provider, command) {
  const entry = config.providers[provider] ?? {};
  if (!object(entry) || entry.oauth !== undefined) throw new Error("Unsupported OAuth override");
  entry.apiKey = command;
  config.providers[provider] = entry;
  return entry;
}

async function projectCopilot(config) {
  const entry = projectProvider(config, COPILOT, copilotCommand);
  const { ModelRuntime, resolveCliModel } = await piSdk();
  const runtime = await ModelRuntime.create({ refreshOnCreate: false, allowModelNetwork: false });
  if (runtime.getError()) throw new Error("Invalid model runtime");
  try {
    const result = await runtime.getAuth(COPILOT, { minOAuthValidityMs: 300_000 });
    const auth = result?.auth;
    if (!auth?.apiKey || !auth.baseUrl) throw new Error("Copilot OAuth unavailable");
    const endpoint = new URL(auth.baseUrl);
    if (endpoint.protocol !== "https:" || endpoint.username || endpoint.password ||
        endpoint.search || endpoint.hash) throw new Error("Unsupported Copilot endpoint");

    const selected = resolveCliModel({ cliModel: selector, modelRuntime: runtime }).model;
    const namesCopilot = selector.split("/", 1)[0].trim().toLowerCase() === COPILOT;
    const available = await runtime.getAvailable(COPILOT);
    if (!available.length ||
        (namesCopilot && selected?.provider !== COPILOT) ||
        (selected?.provider === COPILOT && !available.some(({ id }) => id === selected.id))) {
      throw new Error("Copilot model unavailable");
    }
    // OAuth overrides model URLs at request time. Preserve that priority
    // when the worker uses the bearer as a provider API key.
    entry.baseUrl = auth.baseUrl;
    for (const definition of entry.models ?? []) {
      if (definition.baseUrl !== undefined) definition.baseUrl = auth.baseUrl;
    }
    return auth.apiKey;
  } finally {
    await runtime.settleCredentialWrites();
  }
}

try {
  const models = modelConfig();
  if (codexCommand) {
    const entry = projectProvider(models, CODEX, codexCommand);
    // Codex account routing comes from the JWT in Pi's native adapter.
    const native = "openai-codex-responses";
    if ((entry.api !== undefined && entry.api !== native) ||
        (entry.models ?? []).some(({ api }) => api !== undefined && api !== native)) {
      throw new Error("Unsupported Codex API");
    }
  }
  const copilot = copilotCommand ? await projectCopilot(models) : undefined;
  process.stdout.write(JSON.stringify({ models, copilot }));
} catch {
  // SDK and provider errors can contain credentials.
  process.exitCode = 1;
}
