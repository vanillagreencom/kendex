import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";

const spawnSync = childProcess.spawnSync;
const missingItem = () => ({ status: 44 });
let lookup = missingItem;
let reads = 0;

// Offline units must never ask the signed-in developer's Keychain for data.
childProcess.spawnSync = (command, args, options) => {
	if (command !== "/usr/bin/security") return spawnSync(command, args, options);
	reads++;
	return lookup(args[args.indexOf("-s") + 1]);
};
syncBuiltinESMExports();

export function simulateKeychain(t, { platform = "darwin", read = missingItem } = {}) {
	const previousPlatform = Object.getOwnPropertyDescriptor(process, "platform");
	const previousLookup = lookup;
	const start = reads;
	lookup = read;
	Object.defineProperty(process, "platform", { ...previousPlatform, value: platform });
	t.after(() => {
		lookup = previousLookup;
		Object.defineProperty(process, "platform", previousPlatform);
	});
	return () => reads - start;
}
