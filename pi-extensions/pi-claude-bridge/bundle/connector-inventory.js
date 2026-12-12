// src/connector-inventory.ts
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { homedir, userInfo } from "node:os";
import { dirname, join, resolve } from "node:path";
var CONNECTOR_NS_PREFIX = "mcp__claude_ai_";
var DEFAULT_API_BASE = "https://api.anthropic.com";
var DEFAULT_PROXY_BASE = "https://mcp-proxy.anthropic.com/v1/mcp";
var OAUTH_BETA_HEADER = "oauth-2025-04-20";
var CLAUDE_KEYCHAIN_UNAVAILABLE = "Could not read your Claude sign-in from Keychain. Try again.";
function connectorServerName(connectorName) {
  return `claude.ai ${connectorName.trim()}`;
}
function connectorProxyUrl(installedServerId, proxyBase = DEFAULT_PROXY_BASE) {
  return `${trimTrailingSlashes(proxyBase)}/${encodeURIComponent(installedServerId)}`;
}
function connectorServerNamespace(connectorName) {
  return `${CONNECTOR_NS_PREFIX}${connectorName.trim().replace(/\s+/g, "_")}__`;
}
function selectClaudeCredentialStore(env = process.env) {
  const home = env.HOME || env.USERPROFILE || homedir();
  const defaultDir = join(home, ".claude");
  const configSelector = env.CLAUDE_CONFIG_DIR ?? "";
  const selector = env.CLAUDE_SECURESTORAGE_CONFIG_DIR ?? configSelector;
  const keychainSelector = selector.normalize("NFC");
  const fileDir = resolve(keychainSelector || defaultDir.normalize("NFC"));
  return {
    selector,
    keychainSelector,
    fileDir,
    // Claude Code keeps global metadata under the original config spelling.
    configDir: resolve(configSelector || defaultDir),
    legacyMetadataPath: !configSelector || !selector ? resolve(home, ".claude.json") : void 0
  };
}
function pathsForStore({ fileDir, configDir, legacyMetadataPath }) {
  return [.../* @__PURE__ */ new Set([
    join(fileDir, ".credentials.json"),
    join(fileDir, ".claude.json"),
    ...legacyMetadataPath ? [legacyMetadataPath] : [],
    join(configDir, ".claude.json")
  ])];
}
function credentialCandidatePaths(env = process.env) {
  return pathsForStore(selectClaudeCredentialStore(env));
}
function resolveClaudeOAuth(readFile, env = process.env, options) {
  const source = resolveClaudeOAuthSource(readFile, env, options);
  return source && { accessToken: source.accessToken, organizationUuid: source.organizationUuid };
}
function readClaudeKeychain(service) {
  try {
    const result = spawnSync("/usr/bin/security", ["find-generic-password", "-a", userInfo().username, "-s", service, "-w"], {
      encoding: "utf8",
      timeout: 2e3,
      killSignal: "SIGKILL"
    });
    if (result.error) return { kind: "unavailable" };
    if (result.status === 0) return { kind: "found", raw: result.stdout };
    if (result.status === 44) return { kind: "missing" };
  } catch {
  }
  return { kind: "unavailable" };
}
function parseCredential(raw) {
  if (!raw) return void 0;
  try {
    return JSON.parse(raw);
  } catch {
    return void 0;
  }
}
function resolveClaudeOAuthSource(readFile, env, options) {
  const result = readClaudeOAuthSource(readFile, env, options);
  return result.kind === "found" ? result.source : void 0;
}
function readClaudeOAuthSource(readFile, env, { platform = process.platform, readKeychain = readClaudeKeychain, store = selectClaudeCredentialStore(env) } = {}) {
  let token;
  let organizationUuid;
  let keychainFailed = false;
  const { selector: credentialDir, keychainSelector } = store;
  if (platform === "darwin") {
    const suffix = keychainSelector ? `-${createHash("sha256").update(keychainSelector).digest("hex").slice(0, 8)}` : "";
    const result = readKeychain(`Claude Code-credentials${suffix}`);
    const parsed = result.kind === "found" ? parseCredential(result.raw) : void 0;
    keychainFailed = result.kind === "unavailable" || result.kind === "found" && !parsed;
    const accessToken = nonEmptyString(parsed?.claudeAiOauth?.accessToken);
    if (accessToken) token = { accessToken, credentialPath: void 0 };
    organizationUuid = nonEmptyString(parsed?.oauthAccount?.organizationUuid);
  }
  for (const path of pathsForStore(store)) {
    if (token && organizationUuid) break;
    const parsed = parseCredential(readFile(path));
    if (!token && dirname(path) === store.fileDir) {
      const accessToken = nonEmptyString(parsed?.claudeAiOauth?.accessToken);
      if (accessToken) token = { accessToken, credentialPath: path };
    }
    organizationUuid ??= nonEmptyString(parsed?.oauthAccount?.organizationUuid);
  }
  const missing = keychainFailed ? "keychain" : "missing";
  if (!token) return { kind: missing };
  if (token.credentialPath === void 0) {
    return { kind: "found", source: {
      accessToken: token.accessToken,
      credentialDir,
      // A Keychain login can lack org metadata. The endpoint routes by token.
      organizationUuid: organizationUuid ?? "00000000-0000-0000-0000-000000000000"
    } };
  }
  if (!organizationUuid) return { kind: missing };
  return {
    kind: "found",
    source: { ...token, organizationUuid, credentialDir },
    ...keychainFailed ? { keychainFailed: true } : {}
  };
}
function nonEmptyString(value) {
  return typeof value === "string" && value.trim() ? value.trim() : void 0;
}
function connectorsListUrl(organizationUuid, apiBase = DEFAULT_API_BASE) {
  return `${trimTrailingSlashes(apiBase)}/api/oauth/organizations/${encodeURIComponent(organizationUuid)}/mcp/connectors/list`;
}
function trimTrailingSlashes(value) {
  let end = value.length;
  while (end > 0 && value.charCodeAt(end - 1) === 47) end--;
  return value.slice(0, end);
}
async function listAccountConnectors(deps) {
  const { credentials, apiBase, signal } = deps;
  const fetchImpl = deps.fetchImpl ?? fetch;
  const url = connectorsListUrl(credentials.organizationUuid, apiBase);
  const fail = (key, value, reason) => ({ ok: false, complete: false, reason: redactSecret(`${key}=${JSON.stringify(value)}
${reason}`, credentials.accessToken) });
  let response;
  try {
    response = await fetchImpl(url, {
      method: "POST",
      headers: {
        "Authorization": `Bearer ${credentials.accessToken}`,
        "anthropic-beta": OAUTH_BETA_HEADER,
        "Content-Type": "application/json"
      },
      body: "{}",
      signal
    });
  } catch (error) {
    return fail("connector-request", "transport", `connector list request failed: ${errorText(error)}`);
  }
  let bodyText;
  try {
    bodyText = await response.text();
  } catch (error) {
    const failure = fail("connector-response", "unreadable", `connector list response unreadable: ${errorText(error)}`);
    return response.ok ? failure : { ...failure, httpStatus: response.status };
  }
  if (!response.ok) {
    const failure = fail("connector-http", response.status, `connector list returned HTTP ${response.status}${apiErrorSuffix(bodyText)}`);
    return { ...failure, httpStatus: response.status };
  }
  let parsed;
  try {
    parsed = JSON.parse(bodyText);
  } catch {
    return fail("connector-json", "invalid", "connector list returned a non-JSON body");
  }
  if (!Array.isArray(parsed?.results)) {
    return fail("connector-results", "not-array", "connector list response had no results array");
  }
  const connectors = [];
  for (const raw of parsed.results) {
    const entry = raw;
    const name = nonEmptyString(entry?.name);
    if (!name) {
      return fail("connector-name", connectors.length, "connector list contained an entry with no name");
    }
    connectors.push({
      name,
      installedServerId: nonEmptyString(entry?.installedServerId),
      directoryUuid: nonEmptyString(entry?.directoryUuid),
      installState: nonEmptyString(entry?.installState),
      description: nonEmptyString(entry?.description),
      isAuthless: typeof entry?.isAuthless === "boolean" ? entry.isAuthless : void 0
    });
  }
  return { ok: true, complete: true, connectors };
}
function apiErrorSuffix(bodyText) {
  try {
    const message = JSON.parse(bodyText)?.error?.message;
    return typeof message === "string" && message.trim() ? ` (${message.trim()})` : "";
  } catch {
    return "";
  }
}
function redactSecret(text, secret) {
  if (!secret || secret.length < 8) return text;
  let out = text;
  for (const form of /* @__PURE__ */ new Set([secret, encodeURIComponent(secret)])) {
    out = out.split(form).join("[redacted]");
  }
  return out;
}
function errorText(error) {
  return error instanceof Error ? error.message : String(error);
}
export {
  CLAUDE_KEYCHAIN_UNAVAILABLE,
  connectorProxyUrl,
  connectorServerName,
  connectorServerNamespace,
  connectorsListUrl,
  credentialCandidatePaths,
  listAccountConnectors,
  readClaudeOAuthSource,
  resolveClaudeOAuth,
  resolveClaudeOAuthSource,
  selectClaudeCredentialStore
};
