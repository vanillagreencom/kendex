import * as pi from "@earendil-works/pi-coding-agent";

// Pi 1.11 made the leading @ an editor trigger only and stopped stripping it in file tools.
const hostVersion = pi.VERSION;
const version = typeof hostVersion === "string" ? /^(0|1)\.(0|[1-9]\d*)\.(?:0|[1-9]\d*)$/.exec(hostVersion) : null;
const stripsLeadingAt = version !== null && version[0] === hostVersion && (version[1] === "0" || Number(version[2]) < 11);

export function piFilePath(path: string): string {
	return stripsLeadingAt && path.startsWith("@") ? path.slice(1) : path;
}
