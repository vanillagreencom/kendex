import { isTerminalTaskStatus, taskStatus } from "./outcomes.js";
import { signalProcessGroupOrChild } from "./process-signal.js";
import { spawn, spawnSync } from "node:child_process";
import { childSignal } from "./child-budget.js";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type { Message } from "@earendil-works/pi-ai";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { atomicWriteFile } from "./file-lock.js";
import type { AgentConfig } from "./agents.js";
import { delay, paneSessionModeToRecordMode } from "./format.js";
import { safeFileName, shellQuote } from "./names.js";
import { livePaneRefusal, messageRecord, piBridgeResolverNotice, unknownAgentRefusal } from "./messages.js";
import {
	archivedPaneSessionDir,
	archivedPaneSessions,
	completionPath,
	hasSavedPaneSession,
	inboxDir,
	openRuntimeLane,
	paneReceiptDir,
	paneSessionPath,
} from "./paths.js";

// Environment variable names that the pi-session-bridge child reads
// on startup. The canonical home is
// pi-extensions/pi-session-bridge/extensions/child-session-id.ts
// (PARENT_SESSION_ENV + CHILD_ROLE_ENV). Mirrored here as constants so
// the launcher script doesn't carry magic strings; the bridge package
// is a sibling so we can't import directly without coupling the two
// extension packages. A parity test in
// tests/subagent-bridge-id.test.ts asserts these values match the
// bridge's exported constants.
const PI_BRIDGE_PARENT_SESSION_ENV = "PI_BRIDGE_PARENT_SESSION_ID";
const PI_BRIDGE_CHILD_ROLE_ENV = "PI_BRIDGE_CHILD_ROLE";
const PI_BRIDGE_SUBAGENT_ROLE = "subagent";
export const PI_SUBAGENT_CHILD_PANE_ENV = "PI_SUBAGENT_CHILD_PANE";
import { piUserDir, projectSettingsPath } from "./package-config.js";
import {
	selectedEffortForAgent,
	selectedModelForAgent,
	resolveAgentModel,
	type AgentModelRegistry,
	selectedThinkingLevelForAgent,
	selectedToolsForAgent,
	settingBoolean,
} from "./settings.js";
import {
	appendUniqueDiagnostic,
	createTaskId,
	emitSubagentEvent,
	latestTaskRecord,
	normalizedTaskForDedup,
	paneSessionBelongsToRuntime,
	readPaneRegistry,
	readTaskRegistry,
	samePath,
	updatePaneRegistry,
	updateTaskRegistry,
	upsertTaskRecord,
} from "./tasks.js";
import {
	type BridgeMetadata,
	FIRST_AGENT_COLUMN_ROWS,
	NEXT_AGENT_COLUMN_ROWS,
	PANE_LAUNCHER_VERSION,
	type PaneRegistry,
	type PaneRegistryEntry,
	type PaneTaskRecord,
	type QueuedPaneTask,
	SESSION_BRIDGE_PACKAGE_ID,
	type SingleResult,
} from "./types.js";

/** Command calls always have a deadline; dispatch cancellation propagates to nested probes. */
export interface ExecCaptureOptions { cwd?: string; timeoutMs?: number; signal?: AbortSignal; env?: NodeJS.ProcessEnv; input?: string }
type ExecCaptureResult = { code: number; stdout: string; stderr: string; error?: unknown; interruption?: "timeout" | "aborted" };
type ExecCaptureFn = (command: string, args: string[], options?: ExecCaptureOptions) => Promise<ExecCaptureResult>;
const COMMAND_CAPTURE_LIMIT = 1024 * 1024;
let resolvedPiBridgeCommand: string | undefined;
let latestPiBridgeLookup = 0;
let latestSettledPiBridgeLookup = 0;

async function defaultExecCapture(command: string, args: string[], options: ExecCaptureOptions = {}, spawner: typeof spawn = spawn): Promise<ExecCaptureResult> {
	const signal = options.signal ?? childSignal();
	if (signal?.aborted) return { code: 1, stdout: "", stderr: "Command aborted", error: signal.reason };
	const timeoutMs = Math.max(1, options.timeoutMs ?? 10_000);
	return new Promise((resolve) => {
		const spawnOptions = { cwd: options.cwd, env: options.env ?? process.env, detached: process.platform !== "win32", shell: false, stdio: [options.input === undefined ? "ignore" : "pipe", "pipe", "pipe"] as ["ignore" | "pipe", "pipe", "pipe"] };
		// Keep the shell's fixed lookup separate from bridge arguments, which are data.
		const proc = command === "tmux" ? spawner("tmux", args, spawnOptions)
			: command === "ps" ? spawner("ps", args, spawnOptions)
			: command === "bash" && args.length === 2 && args[0] === "-lc" && args[1] === "command -v pi-bridge || true" ? spawner("bash", ["-lc", "command -v pi-bridge || true"], spawnOptions)
			: command === "kendex" ? spawner("kendex", args, spawnOptions)
			: command === process.execPath ? spawner(process.execPath, args, spawnOptions)
			: resolvedPiBridgeCommand !== undefined && command === resolvedPiBridgeCommand ? spawner(resolvedPiBridgeCommand, args, spawnOptions)
			: undefined;
		if (proc === undefined) {
			const error = new Error(`Command origin is not a fixed probe or the resolved pi-bridge: ${command}`);
			resolve({ code: 1, stdout: "", stderr: error.message, error });
			return;
		}
		let stdout = "";
		let stderr = "";
		let inputError: Error | undefined;
		let failure: { cause: "timeout" | "aborted"; error: Error } | undefined;
		let settled = false;
		let escalation: ReturnType<typeof setTimeout> | undefined;
		let closeBound: ReturnType<typeof setTimeout> | undefined;
		const kill = (sig: NodeJS.Signals) => {
			for (const outcome of signalProcessGroupOrChild(proc, sig)) {
				if (!outcome.ok) stderr += `\nUnable to send ${sig} to ${outcome.target}: ${outcome.error}`;
			}
		};
		const finish = (code: number, error?: unknown) => {
			if (settled) return;
			settled = true;
			if (failure) kill("SIGKILL");
			clearTimeout(timer);
			if (escalation) clearTimeout(escalation);
			if (closeBound) clearTimeout(closeBound);
			signal?.removeEventListener("abort", abort);
			resolve({ code: failure || error ? 1 : code, stdout, stderr: [stderr, failure?.error.message, error ? String(error) : ""].filter(Boolean).join("\n"), error: failure?.error ?? error, interruption: failure?.cause });
		};
		const stop = (error: Error, cause: "timeout" | "aborted" = "timeout") => {
			if (settled || failure) return;
			failure = { cause, error };
			escalation = setTimeout(() => {
				kill("SIGKILL");
				closeBound = setTimeout(() => {
					stderr += "\nCommand termination unconfirmed after SIGKILL";
					proc.stdout?.destroy();
					proc.stderr?.destroy();
					proc.unref();
					finish(1);
				}, 1000);
			}, 1000);
			kill("SIGTERM");
		};
		const abort = () => stop(new Error(`${command} aborted`), "aborted");
		const timer = setTimeout(() => stop(new Error(`${command} timed out after ${timeoutMs}ms`)), timeoutMs);
		signal?.addEventListener("abort", abort, { once: true });
		if (signal?.aborted) abort();
		// Bridge and tmux output is diagnostic data, not an unbounded stream.
		proc.stdout?.on("data", (data) => { stdout = (stdout + data.toString()).slice(-COMMAND_CAPTURE_LIMIT); });
		proc.stderr?.on("data", (data) => { stderr = (stderr + data.toString()).slice(-COMMAND_CAPTURE_LIMIT); });
		proc.on("close", (code) => finish(code ?? 1, inputError));
		proc.on("error", (error) => finish(1, error));
		proc.stdin?.on("error", (error) => { inputError = error; });
		proc.stdin?.end(options.input);
	});
}

let execCaptureImpl: ExecCaptureFn = defaultExecCapture;
let paneTitleSpawn = spawn;

export function setPaneExecCaptureForTests(capture?: ExecCaptureFn): void {
	execCaptureImpl = capture ?? defaultExecCapture;
}

export function setTmuxPaneTitleSpawnForTests(spawner?: typeof spawn): void {
	paneTitleSpawn = spawner ?? spawn;
}

export async function execCapture(command: string, args: string[], options?: ExecCaptureOptions): Promise<ExecCaptureResult> {
	childSignal()?.throwIfAborted();
	const result = await execCaptureImpl(command, args, options);
	childSignal()?.throwIfAborted();
	return result;
}

export async function tmux(args: string[]): Promise<{ code: number; stdout: string; stderr: string }> {
	const result = await execCapture("tmux", args);
	if (result.error) throw result.error;
	return result;
}

/** Whether a tmux server answers this process; `absent` carries the refusal a pane launch reports. */
export type TmuxReach = { kind: "reachable" } | { kind: "absent"; cause: string };

export async function probeTmux(): Promise<TmuxReach> {
	if (!process.env.TMUX) return { kind: "absent", cause: "Persistent pane agents require tmux ($TMUX is unset)." };
	const result = await tmux(["display-message", "-p", "#S"]);
	if (result.code !== 0) return { kind: "absent", cause: `tmux is unavailable: ${result.stderr || result.stdout}`.trim() };
	return { kind: "reachable" };
}

async function killPane(paneId: string): Promise<void> {
	childSignal()?.throwIfAborted();
	const owner = paneOwner();
	const launch = owner && [...owner.launches].find((candidate) => candidate.pane?.id === paneId);
	const result = await tmux(["kill-pane", "-t", paneId]);
	if (result.code !== 0) throw new Error(`Failed to kill tmux pane ${paneId}: ${result.stderr || result.stdout}`);
	if (owner && launch && !owner.cancel.signal.aborted) await discardPaneLaunch(owner, launch);
}

type OwnedPane = { id: string; serverPid: string; pid: string };
type PaneLaunch = { directory: string; sessionFile: string; revoked: boolean; pane?: OwnedPane };
type PaneOwner = {
	pending: Set<Promise<string>>;
	launches: Set<PaneLaunch>;
	cancel: AbortController;
	exit: () => void;
	shutdown?: Promise<void>;
};
// Pi reloads the extension module while keeping its process and panes.
const PANE_OWNER = Symbol.for("kendex.pi-agents-tmux.pane-owner.v1");
const processOwners = globalThis as typeof globalThis & { [PANE_OWNER]?: PaneOwner };
const PANE_IDENTITY_FORMAT = "#{pane_id}|#{pid}|#{pane_pid}";
const PANE_LAUNCH_DIR_ENV = "PI_SUBAGENT_PANE_LAUNCH_DIR";

function paneOwner(): PaneOwner | undefined {
	return processOwners[PANE_OWNER];
}

function readPaneIdentity(line: string): OwnedPane | undefined {
	const identity = /^(%\d+)\|([1-9]\d*)\|([1-9]\d*)$/.exec(line);
	if (!identity) return undefined;
	const [, id, serverPid, pid] = identity;
	return { id, serverPid, pid };
}

// agent-runtime gives Pi ten seconds before SIGKILL. Quit cancels pending
// splits before running bounded pane stops in parallel.
const PANE_STOP_STEP_MS = 2_000;

export function startPaneOwner(): void {
	if (paneOwner()) return;
	const owner: PaneOwner = {
		pending: new Set(), launches: new Set(), cancel: new AbortController(), exit: () => closePaneOwnerOnExit(owner),
	};
	processOwners[PANE_OWNER] = owner;
	// Pi can unload this extension on reload. The fallback belongs to the
	// process and runs only if the async quit handler left work to do.
	process.once("exit", owner.exit);
}

function revokePaneLaunch(launch: PaneLaunch): void {
	if (!launch.revoked) {
		const revoked = `${launch.directory}.revoked`;
		fs.renameSync(launch.directory, revoked);
		launch.directory = revoked;
		launch.revoked = true;
	}
	if (launch.pane) return;
	let receipt: string;
	try {
		receipt = fs.readFileSync(path.join(launch.directory, "receipt"), "utf8");
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code === "ENOENT") return;
		throw error;
	}
	const pane = receipt.endsWith("\n") ? readPaneIdentity(receipt.trimEnd()) : undefined;
	if (!pane) throw new Error("Invalid launcher pane receipt");
	launch.pane = pane;
}

async function discardPaneLaunch(owner: PaneOwner, launch: PaneLaunch): Promise<void> {
	if (!owner.launches.delete(launch)) return;
	try {
		await fs.promises.rm(launch.directory, { recursive: true, force: true });
	} catch (error) {
		console.warn(`pi-agents-tmux pane-receipt-remove-failed ${String(error)}`);
	}
}

async function splitOwnedPane(owner: PaneOwner, args: string[], runtimeRoot: string, paths: { launcherFile: string; sessionFile: string }): Promise<string> {
	const cancelled = childSignal();
	cancelled?.throwIfAborted();
	owner.cancel.signal.throwIfAborted();
	const split = (async () => {
		const receiptRoot = paneReceiptDir(runtimeRoot);
		openRuntimeLane(receiptRoot);
		await fs.promises.mkdir(receiptRoot, { recursive: true, mode: 0o700 });
		const directory = await fs.promises.mkdtemp(path.join(await fs.promises.realpath(receiptRoot), ".pane-"));
		const launch: PaneLaunch = { directory, sessionFile: paths.sessionFile, revoked: false };
		owner.launches.add(launch);
		try {
			const signal = cancelled ? AbortSignal.any([owner.cancel.signal, cancelled]) : owner.cancel.signal;
			signal.throwIfAborted();
			const result = await execCaptureImpl("tmux", [...args, "-e", `${PANE_LAUNCH_DIR_ENV}=${directory}`, "bash", paths.launcherFile], { signal });
			// tmux can print a complete receipt before an after-split-window hook
			// delays the client. Keep it even when that client is interrupted.
			const complete = result.stdout.endsWith("\n") || (result.code === 0 && !result.error);
			launch.pane = complete ? readPaneIdentity(result.stdout.trim()) : undefined;
			if (result.error || result.code !== 0) throw paneCommandError(result);
			signal.throwIfAborted();
			if (!launch.pane) throw new Error("tmux did not return the new pane's identity");
			return launch.pane.id;
		} catch (error) {
			try {
				// The launcher verifies the receipt through the original path before
				// exec. Revocation seals any receipt and prevents late startup.
				revokePaneLaunch(launch);
				if (!launch.pane) await discardPaneLaunch(owner, launch);
			} catch (cause) {
				console.warn(`pi-agents-tmux pane-launch-revoke-failed ${String(cause)}`);
			}
			throw error;
		}
	})();
	owner.pending.add(split);
	try {
		return await split;
	} finally {
		owner.pending.delete(split);
	}
}

export async function stopPaneOwner(): Promise<void> {
	const owner = paneOwner();
	if (!owner) return;
	owner.shutdown ??= closeOwnedPanes(owner);
	await owner.shutdown;
	if (owner.launches.size === 0) process.off("exit", owner.exit);
	if (paneOwner() === owner) delete processOwners[PANE_OWNER];
}

async function closeOwnedPanes(owner: PaneOwner): Promise<void> {
	owner.cancel.abort();
	await Promise.allSettled(owner.pending);
	await Promise.all([...owner.launches].map(async (launch) => {
		let reconciled = false;
		try {
			revokePaneLaunch(launch);
			reconciled = true;
		} catch (error) {
			console.warn(`pi-agents-tmux pane-launch-revoke-failed ${String(error)}`);
		}
		const stopped = !launch.pane || await closeOwnedPane(launch.pane);
		if (reconciled && stopped) await discardPaneLaunch(owner, launch);
	}));
}

function guardedPaneStop({ id, serverPid, pid }: OwnedPane): string[] {
	return [
		"if-shell", "-F", "-t", id,
		`#{&&:#{==:#{pid},${serverPid}},#{==:#{pane_pid},${pid}}}`,
		`kill-pane -t ${id} ; display-message -p ${id}`,
	];
}

function paneCommandError(result: ExecCaptureResult): Error {
	return new Error(result.stderr.trim() || String(result.error ?? result.stdout), { cause: result.error });
}

function paneProcessExists(pid: string): boolean {
	try {
		process.kill(Number(pid), 0);
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code === "ESRCH") return false;
		throw error;
	}
	if (process.platform === "linux") {
		try {
			// kill(pid, 0) also succeeds for zombies, which have already exited.
			// proc_pid_stat(5) puts the state after the parenthesized command name.
			const stat = fs.readFileSync(`/proc/${pid}/stat`, "utf8");
			const commandEnd = stat.lastIndexOf(") ");
			if (commandEnd >= 0 && stat[commandEnd + 2] === "Z") return false;
		} catch {
			// An unavailable process table leaves the signal-zero liveness result.
		}
	}
	return true;
}

async function closeOwnedPane(pane: OwnedPane): Promise<boolean> {
	const { id, pid } = pane;
	try {
		// tmux tests the server and process identity in the same command
		// that kills the pane. A replacement in this slot stays alive.
		const result = await execCaptureImpl("tmux", guardedPaneStop(pane), { timeoutMs: PANE_STOP_STEP_MS, signal: new AbortController().signal });
		if (result.error || result.code !== 0) throw paneCommandError(result);
		// The client may return no receipt after the target pane disappears.
		// A successful guard is followed by a liveness check of the original PID.
		const deadline = AbortSignal.timeout(PANE_STOP_STEP_MS);
		while (paneProcessExists(pid)) {
			deadline.throwIfAborted();
			await delay(25);
		}
		return true;
	} catch (error) {
		console.warn(`pi-agents-tmux shutdown-pane-failed pane=${id} ${String(error)}`);
		return false;
	}
}

function closePaneOwnerOnExit(owner: PaneOwner): void {
	owner.cancel.abort();
	const revoked: PaneLaunch[] = [];
	const commands: string[] = [];
	for (const launch of owner.launches) {
		try {
			revokePaneLaunch(launch);
			revoked.push(launch);
		} catch (error) {
			console.warn(`pi-agents-tmux pane-launch-revoke-failed ${String(error)}`);
		}
		if (launch.pane) {
			if (commands.length > 0) commands.push(";");
			commands.push(...guardedPaneStop(launch.pane));
		}
	}
	if (commands.length > 0) {
		const result = spawnSync("tmux", commands, { encoding: "utf8", timeout: PANE_STOP_STEP_MS, killSignal: "SIGKILL", shell: false });
		if (result.error || result.status !== 0) {
			console.warn(`pi-agents-tmux shutdown-pane-failed ${result.error ?? result.stderr.trim()}`);
			return;
		}
		const waiting = [...owner.launches].flatMap(({ pane }) => pane ? [pane.pid] : []);
		if (waiting.length > 0) {
			const until = performance.now() + PANE_STOP_STEP_MS;
			const pause = new Int32Array(new SharedArrayBuffer(4));
			try {
				while (waiting.some(paneProcessExists)) {
					const left = until - performance.now();
					if (left <= 0) throw new Error("Timed out waiting for the stopped pane processes");
					Atomics.wait(pause, 0, 0, Math.min(left, 25));
				}
			} catch (error) {
				console.warn(`pi-agents-tmux shutdown-pane-failed ${String(error)}`);
			}
		}
	}
	for (const launch of revoked) {
		try {
			fs.rmSync(launch.directory, { recursive: true, force: true });
		} catch (error) {
			console.warn(`pi-agents-tmux pane-receipt-remove-failed ${String(error)}`);
		}
	}
}

async function ensureTmux(): Promise<void> {
	const reach = await probeTmux();
	if (reach.kind === "absent") throw new Error(reach.cause);
}

export async function paneExists(paneId: string): Promise<boolean> {
	const result = await tmux(["display-message", "-p", "-t", paneId, "#{pane_id}"]);
	return result.code === 0 && result.stdout.trim() === paneId;
}

const DELETED_CWD_SUFFIX = " (deleted)";

export interface PaneCwdStaleDetails {
	agent: string;
	paneId: string;
	pid?: string;
	expectedCwd: string;
	actualCwd?: string;
	actualCwdRaw?: string;
	reason: "deleted" | "missing" | "mismatch" | "uninspectable" | "unresolved-pid";
}

export class PaneCwdStaleError extends Error {
	readonly code = "pane-cwd-stale";
	readonly details: PaneCwdStaleDetails;

	constructor(details: PaneCwdStaleDetails) {
		super(formatPaneCwdStaleMessage(details));
		this.name = "PaneCwdStaleError";
		this.details = details;
	}
}

function stripDeletedCwdSuffix(cwd: string): string {
	return cwd.endsWith(DELETED_CWD_SUFFIX) ? cwd.slice(0, -DELETED_CWD_SUFFIX.length) : cwd;
}

function formatPaneCwdStaleMessage(details: PaneCwdStaleDetails): string {
	const actual = details.actualCwdRaw ?? details.actualCwd ?? "(unavailable)";
	const reason = details.reason === "deleted"
		? "pane process cwd was deleted"
		: details.reason === "missing"
			? "pane process cwd no longer exists"
			: details.reason === "mismatch"
				? "pane process cwd differs from requested cwd"
				: details.reason === "unresolved-pid"
					? "pane process pid could not be resolved"
					: "pane process cwd could not be inspected";
	return [
		messageRecord("pane_cwd_stale", details.expectedCwd),
		`Cannot queue a task for ${details.agent} because ${reason}.`,
		`Pane: ${details.paneId}${details.pid ? ` pid=${details.pid}` : ""}`,
		`Actual cwd: ${actual}`,
		`Requested cwd: ${details.expectedCwd}`,
		`Stop the pane with stop_subagent agent=${details.agent} and retry with forceSpawn for a fresh process.`,
	].join("\n");
}

function paneCwdStaleEnvelope(details: PaneCwdStaleDetails, message: string): string {
	return JSON.stringify({ error: { code: "pane-cwd-stale", message, details } });
}

async function paneProcessPid(entry: PaneRegistryEntry): Promise<string | undefined> {
	const result = await tmux(["display-message", "-p", "-t", entry.paneId, "#{pane_pid}"]);
	const tmuxPid = result.code === 0 ? result.stdout.trim() : "";
	if (/^\d+$/.test(tmuxPid)) return tmuxPid;
	const bridgePid = entry.bridgePid?.trim();
	return bridgePid && /^\d+$/.test(bridgePid) ? bridgePid : undefined;
}

export function inspectPaneProcessCwd(entry: Pick<PaneRegistryEntry, "agent" | "paneId">, pid: string | number, expectedCwd: string): PaneCwdStaleDetails | undefined {
	const normalizedPid = String(pid).trim();
	const normalizedExpected = path.resolve(expectedCwd);
	if (!normalizedPid) {
		return { agent: entry.agent, paneId: entry.paneId, expectedCwd: normalizedExpected, reason: "unresolved-pid" };
	}
	if (process.platform !== "linux") return undefined;
	let actualRaw: string;
	try {
		actualRaw = fs.readlinkSync(path.join("/proc", normalizedPid, "cwd"));
	} catch {
		return { agent: entry.agent, paneId: entry.paneId, expectedCwd: normalizedExpected, pid: normalizedPid, reason: "uninspectable" };
	}
	const deleted = actualRaw.endsWith(DELETED_CWD_SUFFIX);
	const actualCwd = stripDeletedCwdSuffix(actualRaw);
	if (deleted) {
		return { agent: entry.agent, paneId: entry.paneId, expectedCwd: normalizedExpected, pid: normalizedPid, actualCwd, actualCwdRaw: actualRaw, reason: "deleted" };
	}
	try {
		const stat = fs.statSync(actualCwd);
		if (!stat.isDirectory()) {
			return { agent: entry.agent, paneId: entry.paneId, expectedCwd: normalizedExpected, pid: normalizedPid, actualCwd, actualCwdRaw: actualRaw, reason: "missing" };
		}
	} catch {
		return { agent: entry.agent, paneId: entry.paneId, expectedCwd: normalizedExpected, pid: normalizedPid, actualCwd, actualCwdRaw: actualRaw, reason: "missing" };
	}
	if (!samePath(actualCwd, normalizedExpected)) {
		return { agent: entry.agent, paneId: entry.paneId, expectedCwd: normalizedExpected, pid: normalizedPid, actualCwd, actualCwdRaw: actualRaw, reason: "mismatch" };
	}
	return undefined;
}

async function assertPaneCwdReusable(entry: PaneRegistryEntry, expectedCwd: string): Promise<void> {
	if (process.platform !== "linux") return;
	const pid = await paneProcessPid(entry);
	if (!pid) throw new PaneCwdStaleError({ agent: entry.agent, paneId: entry.paneId, expectedCwd: path.resolve(expectedCwd), reason: "unresolved-pid" });
	const stale = inspectPaneProcessCwd(entry, pid, expectedCwd);
	if (stale) throw new PaneCwdStaleError(stale);
}

function emitPaneCwdStale(pi: ExtensionAPI, runtimeRoot: string, task: string, entry: PaneRegistryEntry, details: PaneCwdStaleDetails, message: string): void {
	emitSubagentEvent(pi, "subagents:failed", {
		mode: "pane",
		agent: entry.agent,
		paneId: entry.paneId,
		task,
		status: "failed",
		reason: "pane-cwd-stale",
		summary: message,
		error: message,
		runtimeRoot,
		transcriptPath: entry.sessionFile,
		cwdPid: details.pid,
		expectedCwd: details.expectedCwd,
		actualCwd: details.actualCwd,
		actualCwdRaw: details.actualCwdRaw,
		cwdReason: details.reason,
	});
}

async function parentPid(pid: number): Promise<number | undefined> {
	const result = await execCapture("ps", ["-o", "ppid=", "-p", String(pid)]);
	const parsed = Number.parseInt(result.stdout.trim(), 10);
	return result.code === 0 && Number.isInteger(parsed) && parsed > 0 ? parsed : undefined;
}

async function processHasAncestor(pid: number, ancestorPid: number): Promise<boolean> {
	let current: number | undefined = pid;
	const seen = new Set<number>();
	for (let depth = 0; current && depth < 64 && !seen.has(current); depth += 1) {
		if (current === ancestorPid) return true;
		seen.add(current);
		current = await parentPid(current);
	}
	return false;
}

async function paneContainingProcess(pid: number, owner?: PaneOwner): Promise<string | undefined> {
	const opened = owner ? [...owner.launches].filter((launch) => launch.pane !== undefined) : [];
	const tracksPanes = opened.length > 0;
	const format = tracksPanes ? PANE_IDENTITY_FORMAT : "#{pane_id}\t#{pane_pid}";
	// tmux -u preserves the field separator even for a non-UTF-8 locale.
	const result = await tmux(["-u", "list-panes", "-a", "-F", format]);
	if (result.code !== 0) return undefined;
	if (owner && tracksPanes) {
		const rows = result.stdout.trimEnd().split(/\r?\n/).map(readPaneIdentity);
		const serverPid = rows[0]?.serverPid;
		// Never prune from a partial listing or from a listing for a different server.
		if (result.stdout.length < COMMAND_CAPTURE_LIMIT && result.stdout.endsWith("\n")
			&& serverPid && rows.every((row) => row?.serverPid === serverPid)) {
			const live = new Map(rows.flatMap((row) => row ? [[row.id, row.pid] as const] : []));
			if (!owner.cancel.signal.aborted) {
				await Promise.all(opened.filter(({ pane }) => pane?.serverPid === serverPid && live.get(pane.id) !== pane.pid)
					.map((launch) => discardPaneLaunch(owner, launch)));
			}
		}
		for (const row of rows) {
			if (row && await processHasAncestor(pid, Number(row.pid))) return row.id;
		}
		return undefined;
	}
	for (const line of result.stdout.split(/\r?\n/)) {
		const [paneId, panePidText] = line.split("\t");
		const panePid = Number.parseInt(panePidText ?? "", 10);
		if (!paneId || !Number.isInteger(panePid) || panePid <= 0) continue;
		if (await processHasAncestor(pid, panePid)) return paneId;
	}
	return undefined;
}

async function getPrimaryPaneId(owner?: PaneOwner): Promise<string> {
	// TMUX_PANE can be stale; prefer the pane whose subtree contains us.
	const currentPane = await paneContainingProcess(process.pid, owner);
	if (currentPane && (await paneExists(currentPane))) return currentPane;
	if (process.env.TMUX_PANE && (await paneExists(process.env.TMUX_PANE))) return process.env.TMUX_PANE;
	const result = await tmux(["display-message", "-p", "#{pane_id}"]);
	if (result.code === 0 && result.stdout.trim()) return result.stdout.trim();
	throw new Error(`Unable to determine primary tmux pane: ${result.stderr || result.stdout}`.trim());
}

function columnCapacity(group: number): number {
	return group <= 1 ? FIRST_AGENT_COLUMN_ROWS : NEXT_AGENT_COLUMN_ROWS;
}

function sortPaneEntries(entries: PaneRegistryEntry[]): PaneRegistryEntry[] {
	return [...entries].sort((a, b) => a.startedAt.localeCompare(b.startedAt) || a.agent.localeCompare(b.agent));
}

function groupedPaneEntries(registry: PaneRegistry): Map<number, PaneRegistryEntry[]> {
	const groups = new Map<number, PaneRegistryEntry[]>();
	for (const entry of sortPaneEntries(Object.values(registry))) {
		if (!entry.layoutGroup) continue;
		const group = groups.get(entry.layoutGroup) ?? [];
		group.push(entry);
		groups.set(entry.layoutGroup, group);
	}
	return groups;
}

function nextLayoutGroup(registry: PaneRegistry): number {
	const groups = groupedPaneEntries(registry);
	for (let group = 1; group <= 16; group += 1) {
		if ((groups.get(group)?.length ?? 0) < columnCapacity(group)) return group;
	}
	return Math.max(1, groups.size + 1);
}

async function cleanupPaneRegistry(registry: PaneRegistry): Promise<boolean> {
	let changed = false;
	for (const [agentName, entry] of Object.entries(registry)) {
		if (!(await paneExists(entry.paneId))) {
			delete registry[agentName];
			changed = true;
			continue;
		}
		if (entry.launcherVersion !== PANE_LAUNCHER_VERSION) {
			await killPane(entry.paneId);
			delete registry[agentName];
			changed = true;
		}
	}
	return changed;
}

async function rebalanceColumn(entries: PaneRegistryEntry[]): Promise<void> {
	if (entries.length <= 1) return;
	const sorted = sortPaneEntries(entries);
	const heightResult = await tmux(["display-message", "-p", "-t", sorted[0].paneId, "#{window_height}"]);
	const windowHeight = Number.parseInt(heightResult.stdout.trim(), 10);
	if (heightResult.code !== 0 || !Number.isFinite(windowHeight) || windowHeight <= 0) return;

	const availablePaneRows = Math.max(sorted.length, windowHeight - (sorted.length - 1));
	const targetHeight = Math.max(3, Math.floor(availablePaneRows / sorted.length));
	for (const entry of sorted.slice(0, -1)) {
		await tmux(["resize-pane", "-t", entry.paneId, "-y", String(targetHeight)]);
	}
}

async function rebalanceColumns(registry: PaneRegistry, primaryPaneId: string): Promise<void> {
	const groups = groupedPaneEntries(registry);
	const columns = [{ paneId: primaryPaneId, group: 0 }];
	for (const [group, entries] of [...groups.entries()].sort(([a], [b]) => a - b)) {
		const representative = sortPaneEntries(entries)[0];
		if (representative) columns.push({ paneId: representative.paneId, group });
	}
	if (columns.length <= 1) return;

	const measured: Array<{ paneId: string; left: number; windowWidth: number }> = [];
	for (const column of columns) {
		if (!(await paneExists(column.paneId))) continue;
		const result = await tmux(["-u", "display-message", "-p", "-t", column.paneId, "#{pane_left}\t#{window_width}"]);
		const [leftText, windowWidthText] = result.stdout.trim().split("\t");
		const left = Number.parseInt(leftText ?? "", 10);
		const windowWidth = Number.parseInt(windowWidthText ?? "", 10);
		if (result.code === 0 && Number.isFinite(left) && Number.isFinite(windowWidth)) measured.push({ paneId: column.paneId, left, windowWidth });
	}
	if (measured.length <= 1) return;

	measured.sort((a, b) => a.left - b.left);
	const windowWidth = measured[0].windowWidth;
	const availablePaneColumns = Math.max(measured.length, windowWidth - (measured.length - 1));
	const baseWidth = Math.max(10, Math.floor(availablePaneColumns / measured.length));
	const remainder = Math.max(0, availablePaneColumns - baseWidth * measured.length);
	for (const [index, column] of measured.entries()) {
		const targetWidth = baseWidth + (index >= measured.length - remainder ? 1 : 0);
		await tmux(["resize-pane", "-t", column.paneId, "-x", String(targetWidth)]);
	}
}

type PaneTitleRequest = { paneId: string; title: string; options: ExecCaptureOptions };
let titleInFlight: Promise<ExecCaptureResult> | undefined;
let pendingTitle: PaneTitleRequest | undefined;

function drainPaneTitle(): void {
	if (titleInFlight || !pendingTitle) return;
	const { paneId, title, options } = pendingTitle;
	pendingTitle = undefined;
	titleInFlight = defaultExecCapture("tmux", ["select-pane", "-t", paneId, "-T", title], options, paneTitleSpawn);
	void titleInFlight.then((result) => {
		if (result.code !== 0) console.warn(`tmux pane title failed: ${result.stderr}`);
	}).catch((error) => console.warn(`tmux pane title failed: ${String(error)}`)).finally(() => {
		titleInFlight = undefined;
		drainPaneTitle();
	});
}

/** Serialize title commands and keep only the latest pending title, with its target environment. */
export function setCurrentTmuxPaneTitle(title: string, signal?: AbortSignal): void {
	const paneId = process.env.TMUX_PANE;
	if (!paneId) return;
	pendingTitle = { paneId, title, options: { signal: signal ?? childSignal(), env: { ...process.env } } };
	drainPaneTitle();
}

/** Drop queued title work and drain the active command after its caller cancels it. */
export async function drainCurrentTmuxPaneTitle(): Promise<void> {
	pendingTitle = undefined;
	await titleInFlight;
}

function resolveSessionBridgeExtension(cwd?: string): string | undefined {
	const projectPackagesDir = path.join(path.dirname(projectSettingsPath(cwd ?? process.cwd())), "packages");
	const candidates = [
		process.env.PI_SESSION_BRIDGE_EXTENSION,
		path.join(piUserDir(), "packages", SESSION_BRIDGE_PACKAGE_ID, "extensions", "session-bridge.ts"),
		path.join(projectPackagesDir, SESSION_BRIDGE_PACKAGE_ID, "extensions", "session-bridge.ts"),
		path.resolve(cwd ?? process.cwd(), "pi-extensions", "pi-session-bridge", "extensions", "session-bridge.ts"),
	].filter((candidate): candidate is string => Boolean(candidate));
	return candidates.find((candidate) => fs.existsSync(candidate));
}

async function resolvePiBridgeBin(): Promise<string | undefined> {
	// Overlapping lookups settle out of order: the extension's startup lookup can
	// still be waiting on a login shell when a later call resolves. A lookup sets
	// the bridge execCapture admits unless a later-started one already settled,
	// so its caller can run what it returned and a stale result changes nothing.
	const lookup = ++latestPiBridgeLookup;
	const admit = (bin: string | undefined) => {
		if (lookup > latestSettledPiBridgeLookup) {
			latestSettledPiBridgeLookup = lookup;
			resolvedPiBridgeCommand = bin;
		}
		return bin;
	};
	const projectBinDir = path.join(path.dirname(projectSettingsPath(process.cwd())), "bin");
	const projectPackagesDir = path.join(path.dirname(projectSettingsPath(process.cwd())), "packages");
	const candidates = [
		process.env.PI_BRIDGE_BIN,
		path.join(piUserDir(), "bin", "pi-bridge"),
		path.join(piUserDir(), "packages", SESSION_BRIDGE_PACKAGE_ID, "bin", "pi-bridge.js"),
		path.join(projectBinDir, "pi-bridge"),
		path.join(projectPackagesDir, SESSION_BRIDGE_PACKAGE_ID, "bin", "pi-bridge.js"),
	].filter((candidate): candidate is string => Boolean(candidate));
	for (const candidate of candidates) {
		if (fs.existsSync(candidate)) return admit(candidate);
	}
	const result = await execCapture("bash", ["-lc", "command -v pi-bridge || true"]);
	if (result.error) throw result.error;
	const found = result.stdout.trim().split(/\r?\n/)[0];
	return admit(found || undefined);
}

type DiagnosticLogger = (message: string) => void;

function formatResolverFailure(error: unknown): string {
	if (!error || typeof error !== "object") return String(error);
	const candidate = error as { code?: unknown; errno?: unknown; syscall?: unknown; path?: unknown; cwd?: unknown; message?: unknown };
	const fields = ["code", "errno", "syscall", "path", "cwd"] as const;
	const parts = fields.flatMap((field) => {
		const value = candidate[field];
		return value === undefined || value === null || value === "" ? [] : [`${field}=${String(value)}`];
	});
	if (typeof candidate.message === "string" && candidate.message.trim()) parts.push(`message=${candidate.message.trim()}`);
	return parts.length ? parts.join(" ") : String(error);
}

export function createCachedPiBridgeResolver(
	resolve: () => Promise<string | undefined> = resolvePiBridgeBin,
	logDiagnostic?: DiagnosticLogger,
): () => Promise<string | undefined> {
	// interval probes must not re-run path discovery on every tick.
	// Resolve once for the extension lifetime; if the initial lookup fails,
	// emit one structured diagnostic before caching the missing result so later
	// probes can short-circuit without spamming terminal warnings.
	const report = (status: "failed" | "missing", reason: string) => {
		try { logDiagnostic?.(piBridgeResolverNotice(status, reason)); } catch { /* diagnostics are best-effort */ }
	};
	let cached: Promise<string | undefined>;
	try {
		cached = Promise.resolve(resolve()).then(
			(bin) => {
				if (!bin) report("missing", "returned undefined");
				return bin;
			},
			(error) => {
				report("failed", formatResolverFailure(error));
				return undefined;
			},
		);
	} catch (error) {
		report("failed", formatResolverFailure(error));
		cached = Promise.resolve(undefined);
	}
	return () => cached;
}

export { resolvePiBridgeBin };

async function discoverBridgeMetadataForPane(entry: PaneRegistryEntry, timeoutMs = 0): Promise<BridgeMetadata | undefined> {
	const bin = await resolvePiBridgeBin();
	if (!bin) return undefined;
	const deadline = Date.now() + Math.max(0, timeoutMs);
	do {
		const result = await execCapture(bin, ["list", "--json"]);
		if (result.error) throw result.error;
		if (result.code === 0 && result.stdout.trim()) {
			try {
				const instances = (JSON.parse(result.stdout) as Array<Record<string, unknown>>)
					.filter((info) => info && info.stale !== true)
					.sort((a, b) => String(a.startedAt ?? "").localeCompare(String(b.startedAt ?? "")));
				const match = instances.filter((info) => {
					const sessionFile = typeof info.sessionFile === "string" ? info.sessionFile : "";
					return samePath(sessionFile, entry.sessionFile);
				}).at(-1);
				if (match) {
					const pid = match.pid == null ? undefined : String(match.pid);
					const socket = typeof match.socketPath === "string" ? match.socketPath : undefined;
					const sessionFile = typeof match.sessionFile === "string" ? match.sessionFile : undefined;
					if (pid || socket) return { pid, sessionFile, socket };
				}
			} catch {
				// Keep polling until timeout; bridge list output may be transiently incomplete.
			}
		}
		if (Date.now() >= deadline) break;
		await delay(500);
	} while (true);
	return undefined;
}

export async function ensurePaneBridgeMetadata(runtimeRoot: string, entry: PaneRegistryEntry): Promise<BridgeMetadata | undefined> {
	if (!paneSessionBelongsToRuntime(runtimeRoot, entry)) return undefined;
	const metadata = await discoverBridgeMetadataForPane(entry, 2000);
	if ((!metadata?.pid && !metadata?.socket) || !samePath(metadata.sessionFile, entry.sessionFile)) return undefined;
	await updatePaneRegistry(runtimeRoot, (registry) => {
		const current = registry[entry.agent];
		if (current && samePath(current.sessionFile, entry.sessionFile)) {
			current.bridgePid = metadata.pid;
			current.bridgeSocket = metadata.socket;
		}
	});
	entry.bridgePid = metadata.pid;
	entry.bridgeSocket = metadata.socket;
	return metadata;
}

// explicit override for harnesses/tests that import these modules
// directly. Points at the pi entry to spawn children with — either a script
// run under the current runtime or an executable resolved as-is.
export const PI_SUBAGENT_ENTRY_ENV = "PI_SUBAGENT_ENTRY";
// recursion guard independent of entry resolution. Each spawned
// child carries its generation in this env var; spawning refuses past the cap
// so a mis-resolved entry (e.g. a harness script re-running itself) dies at
// depth 3 instead of fork-bombing the machine.
export const PI_SUBAGENT_DEPTH_ENV = "PI_SUBAGENT_DEPTH";
export const MAX_SUBAGENT_DEPTH = 3;

// Basenames that plausibly belong to pi's own entry: the installed `pi` bin
// (@earendil-works/pi-coding-agent bin maps `pi` -> dist/cli.js) and the
// packaged/dev CLI entry (`cli.js` / `cli.ts`). A cheap pre-filter only —
// basenames are spoofable (a harness literally named cli.ts), so a matching
// name must additionally prove pi package identity via entryBelongsToPiPackage.
const PI_ENTRY_BASENAMES = new Set(["pi", "pi.js", "pi.mjs", "pi.ts", "cli.js", "cli.mjs", "cli.ts"]);

export const PI_PACKAGE_NAME = "@earendil-works/pi-coding-agent";

// Verify that the entry belongs to the Pi PACKAGE, not only that its basename
// looks right. Walk up from the
// realpathed script to the NEAREST package.json and accept only when that
// manifest identifies pi: name === PI_PACKAGE_NAME, or its `pi` bin entry
// (object form, or string form on a package literally named `pi`) resolves to
// this very script — merely declaring a `pi` bin is not identity. A missing
// manifest continues the walk (monorepo src/ dirs); any other read failure
// (EACCES, EIO, ...) fails closed immediately so an unreadable nearest
// manifest cannot defer to an ancestor. Unrecognized manifests fail closed —
// the caller falls through to resolving `pi` on PATH.
function entryBelongsToPiPackage(scriptPath: string): boolean {
	let realScript: string;
	try {
		realScript = fs.realpathSync(scriptPath);
	} catch {
		return false;
	}
	const binResolvesToScript = (manifestDir: string, binValue: unknown): boolean => {
		if (typeof binValue !== "string" || !binValue.trim()) return false;
		const resolved = path.resolve(manifestDir, binValue);
		let real: string;
		try {
			real = fs.realpathSync(resolved);
		} catch {
			real = resolved;
		}
		return real === realScript;
	};
	let dir = path.dirname(realScript);
	while (true) {
		const manifestPath = path.join(dir, "package.json");
		let manifestRaw: string | undefined;
		try {
			manifestRaw = fs.readFileSync(manifestPath, "utf-8");
		} catch (error) {
			if ((error as NodeJS.ErrnoException)?.code !== "ENOENT") return false;
			manifestRaw = undefined;
		}
		if (manifestRaw !== undefined) {
			try {
				const manifest = JSON.parse(manifestRaw) as { name?: unknown; bin?: unknown };
				if (manifest.name === PI_PACKAGE_NAME) return true;
				if (manifest.bin && typeof manifest.bin === "object" && binResolvesToScript(dir, (manifest.bin as Record<string, unknown>).pi)) return true;
				if (manifest.name === "pi" && binResolvesToScript(dir, manifest.bin)) return true;
			} catch {
				/* fall through to reject: nearest manifest decides */
			}
			return false;
		}
		const parent = path.dirname(dir);
		if (parent === dir) return false;
		dir = parent;
	}
}

export interface PiInvocation {
	command: string;
	args: string[];
	/** Generation the spawned child must export as PI_SUBAGENT_DEPTH. */
	childDepth: number;
	/**
	 * Entry the spawned child must inherit as PI_SUBAGENT_ENTRY. For
	 * script-form overrides this is the RESOLVED absolute path: a relative
	 * override resolved for THIS spawn would otherwise reach the child
	 * verbatim through process.env and re-resolve from the child's delegated
	 * cwd. Bare commands propagate unchanged (PATH or an
	 * absolute executable — cwd-independent, but tmux pane children do not
	 * reliably inherit the parent's env, so the launcher must export it).
	 * Unset when no override is active.
	 */
	childEntryOverride?: string;
}

export interface PiInvocationRuntime {
	argv1: string | undefined;
	execPath: string;
	env: NodeJS.ProcessEnv;
}

function defaultInvocationRuntime(): PiInvocationRuntime {
	return { argv1: process.argv[1], execPath: process.execPath, env: process.env };
}

export function currentSubagentDepth(env: NodeJS.ProcessEnv = process.env): number {
	const raw = env[PI_SUBAGENT_DEPTH_ENV];
	if (raw === undefined || raw.trim() === "") return 0;
	const parsed = Number.parseInt(raw, 10);
	return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : 0;
}

export function assertSubagentSpawnDepth(env: NodeJS.ProcessEnv = process.env): number {
	const childDepth = currentSubagentDepth(env) + 1;
	if (childDepth > MAX_SUBAGENT_DEPTH) {
		throw new Error(
			`${PI_SUBAGENT_DEPTH_ENV} recursion guard: refusing to spawn a subagent at depth ${childDepth} (max ${MAX_SUBAGENT_DEPTH}). ` +
				`A process chain is re-spawning subagents recursively — check that pi entry resolution (${PI_SUBAGENT_ENTRY_ENV} or argv[1]) points at pi itself, not at a harness script.`,
		);
	}
	return childDepth;
}

function isPiEntryScript(scriptPath: string): boolean {
	return PI_ENTRY_BASENAMES.has(path.basename(scriptPath).toLowerCase());
}

export function getPiInvocation(args: string[], runtime: PiInvocationRuntime = defaultInvocationRuntime()): PiInvocation {
	const childDepth = assertSubagentSpawnDepth(runtime.env);

	const entryOverride = runtime.env[PI_SUBAGENT_ENTRY_ENV]?.trim();
	if (entryOverride) {
		if (/\.(ts|js|mjs|cjs)$/i.test(entryOverride)) {
			// resolve against the PARENT's cwd now — the
			// child later spawns from the delegated agent cwd, where a relative
			// override would ENOENT. Bare commands stay as-is (PATH resolves them).
			const resolvedEntry = path.resolve(entryOverride);
			if (fs.existsSync(resolvedEntry)) {
				return { command: runtime.execPath, args: [resolvedEntry, ...args], childDepth, childEntryOverride: resolvedEntry };
			}
		}
		// a command containing a path separator is never
		// PATH-resolved by the OS, so a relative form like ./bin/pi would ENOENT
		// when the child spawns from the delegated agent cwd. Resolve it against
		// the parent cwd now and propagate the resolved form; separator-free
		// names stay verbatim for PATH resolution.
		const hasSeparator = entryOverride.includes("/") || (path.sep === "\\" && entryOverride.includes("\\"));
		const resolvedCommand = hasSeparator ? path.resolve(entryOverride) : entryOverride;
		return { command: resolvedCommand, args, childDepth, childEntryOverride: resolvedCommand };
	}

	// Compiled pi binary: argv[1] is bun's virtual bundle path; execPath is the
	// pi executable itself and is re-invoked directly below.
	const currentScript = runtime.argv1;
	const isBunVirtualScript = currentScript?.startsWith("/$bunfs/root/");
	// Dev-mode pi (`bun src/cli.ts`, `node dist/cli.js`, or the `pi` bin shim):
	// re-run the same script under the same runtime. Only entries verifiably
	// belonging to the pi package qualify — argv[1] of a process that merely
	// imported these modules: a `bun harness.mjs` calling
	// runSingleAgent) is the harness itself, and re-invoking it forks the
	// harness unboundedly, even when the harness borrows a pi-like basename.
	if (currentScript && !isBunVirtualScript && isPiEntryScript(currentScript) && fs.existsSync(currentScript) && entryBelongsToPiPackage(currentScript)) {
		return { command: runtime.execPath, args: [currentScript, ...args], childDepth };
	}

	const execName = path.basename(runtime.execPath).toLowerCase();
	const isGenericRuntime = /^(node|bun)(\.exe)?$/.test(execName);
	if (!isGenericRuntime) {
		return { command: runtime.execPath, args, childDepth };
	}

	return { command: "pi", args, childDepth };
}

export async function writePromptToTempFile(agentName: string, prompt: string): Promise<{ dir: string; filePath: string }> {
	const tmpDir = await fs.promises.mkdtemp(path.join(os.tmpdir(), "pi-subagent-"));
	const safeName = agentName.replace(/[^\w.-]+/g, "_");
	const filePath = path.join(tmpDir, `prompt-${safeName}.md`);
	try {
		await atomicWriteFile(filePath, prompt);
	} catch (error) {
		await fs.promises.rm(tmpDir, { recursive: true, force: true }).catch(() => undefined);
		throw error;
	}
	return { dir: tmpDir, filePath };
}

export function removePromptTempDir(tmpDir: string): void {
	try {
		fs.rmSync(tmpDir, { recursive: true, force: true });
	} catch {
		/* best-effort; tmp reaper handles leftovers */
	}
}

export async function mapWithConcurrencyLimit<TIn, TOut>(
	items: TIn[],
	concurrency: number,
	fn: (item: TIn, index: number) => Promise<TOut>,
): Promise<TOut[]> {
	if (items.length === 0) return [];
	const limit = Math.max(1, Math.min(concurrency, items.length));
	const results: TOut[] = new Array(items.length);
	let nextIndex = 0;
	const workers = new Array(limit).fill(null).map(async () => {
		while (true) {
			const current = nextIndex++;
			if (current >= items.length) return;
			results[current] = await fn(items[current], current);
		}
	});
	await Promise.all(workers);
	return results;
}

export async function writeLauncher(
	runtimeRoot: string,
	parentSessionId: string,
	cwd: string,
	agent: AgentConfig,
	model: string | undefined,
	thinkingLevel: string | undefined,
	activeTools?: string[],
): Promise<{ sessionFile: string; promptFile: string; launcherFile: string }> {
	const dir = runtimeRoot;
	const safeName = safeFileName(agent.name);
	const sessionsDir = path.join(dir, "sessions");
	const promptsDir = path.join(dir, "prompts");
	const launchersDir = path.join(dir, "launchers");
	await fs.promises.mkdir(sessionsDir, { recursive: true, mode: 0o700 });
	await fs.promises.mkdir(promptsDir, { recursive: true, mode: 0o700 });
	await fs.promises.mkdir(launchersDir, { recursive: true, mode: 0o700 });

	const sessionFile = paneSessionPath(dir, agent.name);
	const promptFile = path.join(promptsDir, `${safeName}.md`);
	const launcherFile = path.join(launchersDir, `${safeName}.sh`);

	await atomicWriteFile(promptFile, agent.systemPrompt);

	const args = ["--name", agent.name, "--session", sessionFile, "--append-system-prompt", promptFile];
	const bridgeExtension = settingBoolean("forceSessionBridgeForPanes", true, cwd) ? resolveSessionBridgeExtension(cwd) : undefined;
	if (bridgeExtension) args.push("-e", bridgeExtension);
	if (model) args.push("--model", model);
	// The same choice the one-shot runner makes: the parent's level, the model
	// id's `:level` suffix, or the agent's own `effort` key, in that order.
	const effort = selectedEffortForAgent(agent, model, thinkingLevel);
	if (effort && effort !== "off") args.push("--thinking", effort);
	const selectedTools = selectedToolsForAgent(agent, cwd, ["complete_subagent"], activeTools);
	if (selectedTools && selectedTools.length > 0) args.push("--tools", selectedTools.join(","));

	const invocation = getPiInvocation(args);
	const command = [invocation.command, ...invocation.args].map(shellQuote).join(" ");
	const script = `#!/usr/bin/env bash
set -euo pipefail
cd ${shellQuote(cwd)}
export ${PI_SUBAGENT_DEPTH_ENV}=${invocation.childDepth}
${invocation.childEntryOverride ? `export ${PI_SUBAGENT_ENTRY_ENV}=${shellQuote(invocation.childEntryOverride)}` : `unset ${PI_SUBAGENT_ENTRY_ENV}`}
export PI_SUBAGENT_CHILD_AGENT=${shellQuote(agent.name)}
${agent.color ? `export PI_SUBAGENT_CHILD_COLOR=${shellQuote(agent.color)}` : "unset PI_SUBAGENT_CHILD_COLOR"}
export ${PI_SUBAGENT_CHILD_PANE_ENV}=1
export PI_SUBAGENT_PARENT_SESSION_ID=${shellQuote(parentSessionId)}
# kendex#60 workaround: pi-session-bridge reads these on startup and
# synthesizes a unique <parent>:c<pid> session id so 'pi-bridge state
# --session <id>' no longer matches the parent's bridge too.
export ${PI_BRIDGE_PARENT_SESSION_ENV}=${shellQuote(parentSessionId)}
export ${PI_BRIDGE_CHILD_ROLE_ENV}=${shellQuote(PI_BRIDGE_SUBAGENT_ROLE)}
# Inherit cached 1Password service-account token if available so the child
# pi can read op:// refs without triggering the desktop CLI integration
# prompt. No-op for users who don't use 1Password (file won't exist).
if [ -z "\${OP_SERVICE_ACCOUNT_TOKEN:-}" ] && [ -r "/run/user/\$(id -u)/op-service-account-token" ]; then
    __op_tok=\$(cat "/run/user/\$(id -u)/op-service-account-token" 2>/dev/null || true)
    [ -n "\$__op_tok" ] && export OP_SERVICE_ACCOUNT_TOKEN="\$__op_tok"
    unset __op_tok
fi
# Publish the original pane process before starting Pi. A revoked directory
# cannot authorize a launch after its tmux client has returned.
if [ -n "\${${PANE_LAUNCH_DIR_ENV}:-}" ]; then
    launch_dir="\${${PANE_LAUNCH_DIR_ENV}}"
    unset ${PANE_LAUNCH_DIR_ENV}
    pane_id="\${TMUX_PANE:?}"
    server_pid=$(tmux display-message -p -t "$pane_id" '#{pid}')
    [[ "$server_pid" =~ ^[1-9][0-9]*$ ]]
    pane_identity="$pane_id|$server_pid|$$"
    pending="$launch_dir/receipt.$$"
    (umask 077; set -o noclobber; printf '%s\\n' "$pane_identity" > "$pending")
    ln "$pending" "$launch_dir/receipt"
    IFS= read -r published < "$launch_dir/receipt"
    [ "$published" = "$pane_identity" ]
fi
exec ${command}
`;
	await atomicWriteFile(launcherFile, script, 0o700);

	return { sessionFile, promptFile, launcherFile };
}

export async function ensurePersistentPane(
	runtimeRoot: string,
	parentSessionId: string,
	cwd: string,
	agent: AgentConfig,
	parentModel: string | undefined,
	parentThinkingLevel: string | undefined,
	activeTools?: string[],
	modelRegistry?: AgentModelRegistry,
): Promise<PaneRegistryEntry> {
	const owner = paneOwner();
	await ensureTmux();

	let entry: PaneRegistryEntry | undefined;
	let reusedExisting = false;
	let layoutGroup: number | undefined;
	let primaryPaneId: string | undefined;

	await updatePaneRegistry(runtimeRoot, async (registry) => {
		await cleanupPaneRegistry(registry);

		const existing = registry[agent.name];
		if (existing && (await paneExists(existing.paneId))) {
			await assertPaneCwdReusable(existing, cwd);
			entry = existing;
			reusedExisting = true;
			return;
		}
		if (owner) {
			const sessionFile = paneSessionPath(runtimeRoot, agent.name);
			for (const launch of owner.launches) {
				if (launch.sessionFile !== sessionFile) continue;
				revokePaneLaunch(launch);
				if (launch.pane && !await closeOwnedPane(launch.pane)) {
					throw new Error(`Unable to stop the previous pane for ${agent.name}.`);
				}
				await discardPaneLaunch(owner, launch);
			}
		}

		const selectedModel = await resolveAgentModel(agent, parentModel, cwd, modelRegistry, execCapture);
		const selectedThinking = selectedThinkingLevelForAgent(parentThinkingLevel, cwd);
		const selectedEffort = selectedEffortForAgent(agent, selectedModelForAgent(agent, parentModel, cwd), selectedThinking);
		const paths = await writeLauncher(runtimeRoot, parentSessionId, cwd, agent, selectedModel, selectedEffort, activeTools);
		const windowName = `agent:${agent.name}`;
		primaryPaneId = await getPrimaryPaneId(owner);
		layoutGroup = nextLayoutGroup(registry);
		const groupEntries = groupedPaneEntries(registry).get(layoutGroup) ?? [];
		const splitHorizontally = groupEntries.length === 0;
		const splitTarget = splitHorizontally ? primaryPaneId : groupEntries[0].paneId;
		const splitPercent = splitHorizontally ? "50" : String(Math.max(10, Math.floor(100 / (groupEntries.length + 1))));
		// Pass the lane's state directory across the tmux session boundary. tmux treats a trailing semicolon as a command separator.
		const orchStateDir = process.env.ORCH_STATE_DIR;
		const paneStateDir = orchStateDir?.endsWith(";") ? `${orchStateDir.slice(0, -1)}\\;` : orchStateDir;
		const args = [
			"split-window",
			splitHorizontally ? "-h" : "-v",
			"-d",
			"-P",
			"-F",
			owner ? PANE_IDENTITY_FORMAT : "#{pane_id}",
			"-p",
			splitPercent,
			"-t",
			splitTarget,
			"-c",
			cwd,
			...(paneStateDir === undefined ? [] : ["-e", `ORCH_STATE_DIR=${paneStateDir}`]),
		];
		let paneId: string;
		try {
			if (owner) {
				paneId = await splitOwnedPane(owner, args, runtimeRoot, paths);
			} else {
				const result = await tmux([...args, "bash", paths.launcherFile]);
				if (result.code !== 0) throw new Error(result.stderr || result.stdout);
				paneId = result.stdout.trim();
			}
		} catch (error) {
			throw new Error(`Failed to launch tmux pane for ${agent.name}: ${String(error)}`, { cause: error });
		}
		await tmux(["select-pane", "-t", paneId, "-T", windowName]);
		await tmux(["set-window-option", "-t", paneId, "pane-border-status", "top"]);
		await tmux([
			"set-window-option",
			"-t",
			paneId,
			"pane-border-format",
			"#{?pane_active,#[bold],} #T #[default]",
		]);

		const created: PaneRegistryEntry = {
			agent: agent.name,
			paneId,
			windowName,
			cwd,
			sessionFile: paths.sessionFile,
			promptFile: paths.promptFile,
			launcherFile: paths.launcherFile,
			model: selectedModel,
			effort: selectedEffort,
			thinkingLevel: selectedThinking,
			startedAt: new Date().toISOString(),
			launcherVersion: PANE_LAUNCHER_VERSION,
			layoutGroup,
			primaryPaneId,
		};
		registry[agent.name] = created;
		entry = created;
	});

	if (!entry) throw new Error(`ensurePersistentPane failed for ${agent.name}`);
	if (reusedExisting) return entry;

	const bridge = await discoverBridgeMetadataForPane(entry, 5000);
	if (bridge?.pid || bridge?.socket) {
		await updatePaneRegistry(runtimeRoot, (registry) => {
			const current = registry[agent.name];
			if (current && current.paneId === entry!.paneId) {
				if (bridge.pid) current.bridgePid = bridge.pid;
				if (bridge.socket) current.bridgeSocket = bridge.socket;
				entry = current;
			}
		});
	}

	if (layoutGroup !== undefined && primaryPaneId) {
		const snapshot = await readPaneRegistry(runtimeRoot);
		await rebalanceColumn([...(groupedPaneEntries(snapshot).get(layoutGroup) ?? [])]);
		await rebalanceColumns(snapshot, primaryPaneId);
	}
	return entry;
}

function buildDelegation(agent: AgentConfig, task: string, outboxFile: string, taskId: string): string {
	const compactTask = task.trim();
	const schema = JSON.stringify({
		agent: agent.name,
		taskId,
		status: "completed|blocked|failed",
		summary: "1-3 sentence result",
		filesChanged: ["path/or empty"],
		validation: ["command/result or empty"],
		notes: "optional",
	});
	return [
		`Task for ${agent.name}`,
		`Task ID: ${taskId}`,
		"",
		compactTask,
		"",
		"When done, first print one brief final message describing what you produced. Then call complete_subagent with status, summary, filesChanged, validation, and optional notes, and go idle.",
		`If complete_subagent is unavailable, write exactly one JSON object to ${outboxFile} using this schema: ${schema}`,
		"Do not complete before the work is actually done.",
	].join("\n");
}

export async function queuePersistentPaneTask(
	runtimeRoot: string,
	parentSessionId: string,
	defaultCwd: string,
	agent: AgentConfig,
	task: string,
	cwd: string | undefined,
	parentModel: string | undefined,
	parentThinkingLevel: string | undefined,
	pi: ExtensionAPI,
	activeTools?: string[],
	modelRegistry?: AgentModelRegistry,
): Promise<QueuedPaneTask> {
	const effectiveCwd = cwd ?? defaultCwd;
	const existingRegistry = await readPaneRegistry(runtimeRoot);
	const existing = existingRegistry[agent.name];
	const liveExisting = existing && (await paneExists(existing.paneId)) ? existing : undefined;
	const activeDuplicate = Object.values(await readTaskRegistry(runtimeRoot))
		.filter((record) => record.agent === agent.name && (taskStatus(record.status).phase === "working"))
		.find((record) => normalizedTaskForDedup(record.task) === normalizedTaskForDedup(task));
	const ensureReusablePane = async () => {
		try {
			return await ensurePersistentPane(runtimeRoot, parentSessionId, effectiveCwd, agent, parentModel, parentThinkingLevel, activeTools, modelRegistry);
		} catch (error) {
			if (error instanceof PaneCwdStaleError && liveExisting) emitPaneCwdStale(pi, runtimeRoot, task, liveExisting, error.details, error.message);
			throw error;
		}
	};
	if (activeDuplicate && liveExisting) {
		const pane = await ensureReusablePane();
		return {
			pane,
			taskId: activeDuplicate.taskId,
			outboxFile: activeDuplicate.outboxFile ?? completionPath(runtimeRoot, agent.name, activeDuplicate.taskId),
			taskFile: activeDuplicate.inboxFile ?? activeDuplicate.processingFile ?? path.join(inboxDir(runtimeRoot, agent.name), `${safeFileName(activeDuplicate.taskId)}.md`),
			sessionMode: "live",
			duplicate: true,
		};
	}
	const hadLivePane = Boolean(liveExisting);
	const hadSavedSession = hasSavedPaneSession(runtimeRoot, agent.name);
	const pane = await ensureReusablePane();
	const effort = pane.effort ?? selectedEffortForAgent(agent, pane.model, pane.thinkingLevel);
	const sessionMode: "live" | "resumed" | "new" = hadLivePane ? "live" : hadSavedSession ? "resumed" : "new";
	if (!hadLivePane) {
		emitSubagentEvent(pi, "subagents:created", {
			mode: "pane",
			agent: agent.name,
			paneId: pane.paneId,
			runtimeRoot,
			transcriptPath: pane.sessionFile,
			model: pane.model,
			effort,
		});
	}

	const taskId = createTaskId(agent.name);
	const outboxFile = completionPath(runtimeRoot, agent.name, taskId);
	await fs.promises.mkdir(path.dirname(outboxFile), { recursive: true, mode: 0o700 });
	const delegation = buildDelegation(agent, task, outboxFile, taskId);
	const taskFile = path.join(inboxDir(runtimeRoot, agent.name), `${safeFileName(taskId)}.md`);
	await fs.promises.mkdir(path.dirname(taskFile), { recursive: true, mode: 0o700 });
	childSignal()?.throwIfAborted();
	await fs.promises.writeFile(taskFile, delegation, { encoding: "utf-8", mode: 0o600 });
	const now = new Date().toISOString();
	await updatePaneRegistry(runtimeRoot, (registry) => {
		if (registry[agent.name]) {
			registry[agent.name].lastTaskAt = now;
			registry[agent.name].lastTaskId = taskId;
		}
	});
	await upsertTaskRecord(runtimeRoot, {
		taskId,
		agent: agent.name,
		task,
		status: "queued",
		sessionMode: paneSessionModeToRecordMode(sessionMode),
		kind: "pane",
		paneId: pane.paneId,
		model: pane.model,
		effort,
		inboxFile: taskFile,
		outboxFile,
		transcriptPath: pane.sessionFile,
		createdAt: now,
		updatedAt: now,
	});
	emitSubagentEvent(pi, "subagents:queued", {
		mode: "pane",
		agent: agent.name,
		taskId,
		task,
		status: "queued",
		paneId: pane.paneId,
		runtimeRoot,
		transcriptPath: pane.sessionFile,
		completionPath: outboxFile,
		sessionMode: paneSessionModeToRecordMode(sessionMode),
		model: pane.model,
		effort,
	});
	return { pane, taskId, outboxFile, taskFile, sessionMode };
}

export async function stopPersistentPane(runtimeRoot: string, agentName: string): Promise<PaneRegistryEntry> {
	let stopped: PaneRegistryEntry | undefined;
	await updatePaneRegistry(runtimeRoot, async (registry) => {
		const entry = registry[agentName];
		if (!entry) throw new Error(`No pane registry entry for agent: ${agentName || "(missing)"}`);
		if (await paneExists(entry.paneId)) await killPane(entry.paneId);
		childSignal()?.throwIfAborted();
		stopped = entry;
		delete registry[entry.agent];
	});
	if (!stopped) throw new Error(`No pane registry entry for agent: ${agentName || "(missing)"}`);
	const now = new Date().toISOString();
	await updateTaskRegistry(runtimeRoot, (records) => {
		for (const record of Object.values(records)) {
			if (record.agent !== stopped!.agent || isTerminalTaskStatus(record.status)) continue;
			record.status = "blocked";
			record.completedAt = record.completedAt ?? now;
			record.updatedAt = now;
			record.summary = record.summary ?? `Pane for ${stopped!.agent} was stopped before the task completed.`;
			record.diagnostics = appendUniqueDiagnostic(record.diagnostics, `Pane stopped at ${now}.`);
		}
	});
	return stopped;
}

/** What `stop_subagent` retires: a live pane, or nothing when the agent's latest task ran headless and holds no pane. */
export type SubagentRetirement = { kind: "pane"; entry: PaneRegistryEntry } | { kind: "headless"; record: PaneTaskRecord };

export async function retireSubagent(runtimeRoot: string, agentName: string): Promise<SubagentRetirement> {
	childSignal()?.throwIfAborted();
	if (!(await readPaneRegistry(runtimeRoot))[agentName]) {
		const latest = latestTaskRecord(await readTaskRegistry(runtimeRoot), agentName);
		if (latest?.kind === "oneshot") return { kind: "headless", record: latest };
	}
	return { kind: "pane", entry: await stopPersistentPane(runtimeRoot, agentName) };
}

export async function resetPersistentPaneSession(runtimeRoot: string, agentName: string): Promise<string | undefined> {
	childSignal()?.throwIfAborted();
	const sessionFile = paneSessionPath(runtimeRoot, agentName);
	try {
		await fs.promises.access(sessionFile);
	} catch {
		return undefined;
	}
	const archiveDir = path.join(runtimeRoot, "sessions", "archived");
	await fs.promises.mkdir(archiveDir, { recursive: true, mode: 0o700 });
	const archived = path.join(archiveDir, `${safeFileName(agentName)}-${Date.now()}.jsonl`);
	childSignal()?.throwIfAborted();
	await fs.promises.rename(sessionFile, archived);
	return archived;
}

export async function restoreArchivedPaneSession(runtimeRoot: string, agentName: string, selector = "latest"): Promise<string> {
	const archives = archivedPaneSessions(runtimeRoot, agentName);
	if (archives.length === 0) throw new Error(`No archived pane sessions found for ${agentName}.`);
	const wanted = selector.trim() || "latest";
	const selected = wanted === "latest" || wanted === "latest-archived"
		? archives[0]
		: archives.find((file) => file === wanted || path.basename(file) === wanted || path.basename(file).includes(wanted));
	if (!selected) throw new Error(`No archived pane session for ${agentName} matched "${wanted}". Available: ${archives.map((file) => path.basename(file)).join(", ")}`);
	await resetPersistentPaneSession(runtimeRoot, agentName);
	await fs.promises.mkdir(path.dirname(paneSessionPath(runtimeRoot, agentName)), { recursive: true, mode: 0o700 });
	childSignal()?.throwIfAborted();
	await fs.promises.copyFile(selected, paneSessionPath(runtimeRoot, agentName));
	return selected;
}

export async function runPersistentPaneAgent(
	defaultCwd: string,
	runtimeRoot: string,
	parentSessionId: string,
	agents: AgentConfig[],
	agentName: string,
	task: string,
	cwd: string | undefined,
	parentModel: string | undefined,
	parentThinkingLevel: string | undefined,
	step: number | undefined,
	pi: ExtensionAPI,
	forceSpawn = false,
	resumeSession?: string,
	onAgentStopped?: (agentName: string) => void,
	modelRegistry?: AgentModelRegistry,
): Promise<SingleResult> {
	const agent = agents.find((a) => a.name === agentName);
	if (!agent) {
		return {
			agent: agentName,
			agentSource: "unknown",
			task,
			kind: "pane",
			refused: true,
			exitCode: 1,
			messages: [],
			stderr: unknownAgentRefusal(agentName, agents),
			usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, cost: 0, contextTokens: 0, turns: 0 },
			step,
		};
	}

	if (resumeSession?.trim()) {
		if (forceSpawn) {
			const stderr = "Cannot use resumeSession with forceSpawn: resumeSession restores an archived pane session, while forceSpawn starts fresh.";
			return {
				agent: agent.name,
				agentSource: agent.source,
				task,
				kind: "pane",
				refused: true,
				exitCode: 1,
				messages: [],
				stderr,
				stopReason: "error",
				errorMessage: stderr,
				usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, cost: 0, contextTokens: 0, turns: 0 },
				step,
			};
		}
		const registry = await readPaneRegistry(runtimeRoot);
		const existing = registry[agent.name];
		if (existing && (await paneExists(existing.paneId))) {
			await stopPersistentPane(runtimeRoot, agent.name);
			onAgentStopped?.(agent.name);
		}
		await restoreArchivedPaneSession(runtimeRoot, agent.name, resumeSession);
	} else if (forceSpawn) {
		const registry = await readPaneRegistry(runtimeRoot);
		const existing = registry[agent.name];
		if (existing && (await paneExists(existing.paneId))) {
			const stderr = livePaneRefusal(agent.name, existing.windowName);
			return {
				agent: agent.name,
				agentSource: agent.source,
				task,
				kind: "pane",
				refused: true,
				exitCode: 1,
				messages: [],
				stderr,
				stopReason: "error",
				errorMessage: stderr,
				usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, cost: 0, contextTokens: 0, turns: 0 },
				step,
			};
		}
		await resetPersistentPaneSession(runtimeRoot, agent.name);
	}

	let queued: QueuedPaneTask;
	try {
		queued = await queuePersistentPaneTask(runtimeRoot, parentSessionId, defaultCwd, agent, task, cwd, parentModel, parentThinkingLevel, pi, pi.getActiveTools(), modelRegistry);
	} catch (error) {
		if (!(error instanceof PaneCwdStaleError)) throw error;
		const stderr = error.message;
		return {
			agent: agent.name,
			agentSource: agent.source,
			task,
			// The guard fires before anything is queued, so this result carries no
			// taskId. The lane is still pane; the badge reads it from `kind`.
			kind: "pane",
			refused: true,
			exitCode: 1,
			messages: [],
			stderr,
			stopReason: "pane-cwd-stale",
			errorMessage: stderr,
			errorEnvelope: paneCwdStaleEnvelope(error.details, stderr),
			diagnostics: [paneCwdStaleEnvelope(error.details, stderr)],
			usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, cost: 0, contextTokens: 0, turns: 0 },
			paneId: error.details.paneId,
			transcriptPath: (await readPaneRegistry(runtimeRoot))[agent.name]?.sessionFile,
			step,
		};
	}
	const sessionText = queued.sessionMode === "live" ? "reused live pane" : queued.sessionMode === "resumed" ? "resumed saved pane session" : "started new pane session";
	// Surface the taskId in the assistant-visible content so the orchestrator
	// can persist it without an extra get_subagent_result round-trip. The
	// structured `taskId` field on the return is preserved for tool callers
	// that read it directly; this text exists for harnesses that only see the
	// content text of a tool result.
	const text = queued.duplicate
		? `Duplicate task for ${agent.name} already queued; reused existing task ${queued.taskId}. Task ID: ${queued.taskId}`
		: `Queued task for ${agent.name} (${sessionText}). Task ID: ${queued.taskId}`;
	return {
		agent: agent.name,
		agentSource: agent.source,
		task,
		kind: "pane",
		sessionMode: paneSessionModeToRecordMode(queued.sessionMode),
		exitCode: 0,
		messages: [{ role: "assistant", content: [{ type: "text", text }], timestamp: Date.now() } as Message],
		stderr: "",
		usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, cost: 0, contextTokens: 0, turns: 0 },
		model: queued.pane.model,
		taskId: queued.taskId,
		paneId: queued.pane.paneId,
		queuedTaskFile: queued.taskFile,
		queuedOutboxFile: queued.outboxFile,
		paneSessionMode: queued.sessionMode,
		duplicateQueued: queued.duplicate,
		transcriptPath: queued.pane.sessionFile,
		step,
	};
}

export { archivedPaneSessionDir, archivedPaneSessions, hasSavedPaneSession };
