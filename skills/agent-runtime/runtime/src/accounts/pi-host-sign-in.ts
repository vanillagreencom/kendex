import type { Credential, CredentialStore } from "@earendil-works/pi-ai";
import { type ExtensionAPI, getPackageDir, ModelRuntime, type ProviderModelConfig } from "@earendil-works/pi-coding-agent";
import { closeSync, constants, fstatSync, ftruncateSync, openSync, readFileSync, realpathSync, writeFileSync, writeSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

type Failure = "model-unavailable" | "credential-unavailable" | "endpoint-unusable";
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
  const account = process.env.KENDEX_PI_SIGN_IN_HOME;
  if (!reply || !account) throw new Error("Pi sign-in paths are missing");
  const publish = (result: Reply) => writeFileSync(reply, JSON.stringify(result), { flag: "wx", mode: 0o600 });

  pi.on("session_start", async (_event, ctx) => {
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
    let result: Reply;
    try {
      const registry = await ModelRuntime.create({ credentials: signIns(account) });
      // Resolving through Pi awaits the store's mutation.
      const auth = (await registry.getAuth(provider))?.auth;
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

// This store hands Pi sign-in records alone, as data. It opens the file once
// per use, never through a link, and saves into the file it opened.
function signIns(account: string): CredentialStore {
  const signIn = (record?: Credential) => (record?.type === "oauth" ? record : undefined);
  const use = async <T>(access: number, run: (fd: number, records: Record<string, Credential>) => T | Promise<T>) => {
    const fd = openSync(join(account, "auth.json"), access | constants.O_NOFOLLOW | constants.O_NONBLOCK);
    try {
      const entry = fstatSync(fd);
      if (!entry.isFile() || entry.nlink !== 1) throw new Error("the sign-in file is linked or not regular");
      return await run(fd, JSON.parse(readFileSync(fd, "utf8").replace(/^\uFEFF/, "")));
    } finally { closeSync(fd); }
  };
  return {
    read: (provider) => use(constants.O_RDONLY, (_fd, records) => signIn(records[provider])),
    list: async () => [],
    modify: async (provider, change) => {
      // The lock every Pi on this file takes, with the bounds of its own store.
      // Only the folder is resolved, so a linked name moves no lock either.
      const { lock } = createRequire(join(getPackageDir(), "package.json"))("proper-lockfile");
      const retries = { retries: 30, minTimeout: 1_000, maxTimeout: 1_000 };
      const release = await lock(join(realpathSync(account), "auth.json"), { realpath: false, stale: 30_000, retries });
      return use(constants.O_RDWR, async (fd, records) => {
        const next = await change(signIn(records[provider]));
        if (!next) return signIn(records[provider]);
        const text = Buffer.from(JSON.stringify({ ...records, [provider]: next }, null, 2));
        if (writeSync(fd, text, 0, text.length, 0) !== text.length) throw new Error("the sign-in was not saved whole");
        ftruncateSync(fd, text.length);
        return next;
      }).finally(release);
    },
    delete: async () => { throw new Error("the sign-in step removes no record"); },
  };
}

function trustedEndpoint(value: string): boolean {
  const url = URL.parse(value);
  return !!url && url.protocol === "https:" && !url.username && !url.password && !url.search && !url.hash;
}
