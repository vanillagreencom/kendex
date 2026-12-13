import { isAbsolute, join, resolve } from "node:path";
import { expandHome, piSettingsPaths, readPackageConfig, readSettingsFiles } from "./package-config.js";
import { resolveSettingsRelativePath } from "./paths.js";
import { DEFAULT_SHORTCUT, PACKAGE_ID, type Scope, type SortMode, type kendexConfig } from "./types.js";

export function readkendexConfig(cwd?: string): kendexConfig {
	return readPackageConfig(PACKAGE_ID, cwd);
}

export function settingBoolean(key: string, fallback: boolean, cwd?: string): boolean {
	const value = readkendexConfig(cwd)[key];
	return typeof value === "boolean" ? value : fallback;
}

export function settingString(key: string, fallback: string, cwd?: string): string {
	const value = readkendexConfig(cwd)[key];
	return typeof value === "string" && value.trim().length > 0 ? value.trim() : fallback;
}

export function settingStringAllowEmpty(key: string, fallback: string, cwd?: string): string {
	const value = readkendexConfig(cwd)[key];
	return typeof value === "string" ? value.trim() : fallback;
}

export function settingNumber(key: string, fallback: number, cwd?: string): number {
	const value = readkendexConfig(cwd)[key];
	const parsed = typeof value === "number" ? value : typeof value === "string" ? Number(value) : Number.NaN;
	return Number.isFinite(parsed) ? parsed : fallback;
}

export function settingScope(cwd?: string): Scope {
	return settingString("defaultScope", "current", cwd).toLowerCase() === "all" ? "all" : "current";
}

export function settingSort(cwd?: string): SortMode {
	const value = settingString("defaultSort", "threaded", cwd).toLowerCase();
	return value === "recent" || value === "relevance" ? value : "threaded";
}

export function configuredShortcut(cwd?: string): string | undefined {
	const shortcut = settingStringAllowEmpty("shortcutKey", DEFAULT_SHORTCUT, cwd).trim().toLowerCase();
	if (!shortcut || shortcut === "none" || shortcut === "off" || shortcut === "false") return undefined;
	if (shortcut === "alt+shift+r" || shortcut === "ctrl+shift+r") return DEFAULT_SHORTCUT;
	return shortcut;
}

export function configuredSessionDir(cwd: string): string | undefined {
	const envDir = process.env.PI_CODING_AGENT_SESSION_DIR?.trim();
	if (envDir) return resolveSettingsRelativePath(envDir, join(resolve(cwd), ".pi", "settings.json"));
	let configured: string | undefined;
	for (const file of readSettingsFiles(piSettingsPaths(cwd))) {
		if (file.kind !== "parsed") continue;
		const sessionDir = file.settings.sessionDir;
		if (typeof sessionDir !== "string" || !sessionDir.trim()) continue;
		const expanded = expandHome(sessionDir.trim());
		// Pi opens relative session directories from the checkout.
		configured = isAbsolute(expanded) ? expanded : resolve(cwd, expanded);
	}
	return configured;
}
