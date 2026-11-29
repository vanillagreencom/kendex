// node_modules/cc-session-io/dist/chunk-7RWUSC7F.js
import { realpathSync } from "fs";
import { homedir } from "os";
import { join } from "path";
var MAX_SANITIZED_LENGTH = 200;
function getClaudeDir(claudeDir) {
  return claudeDir ?? process.env.CLAUDE_CONFIG_DIR ?? join(homedir(), ".claude");
}
function normalizeProjectPath(projectPath) {
  try {
    return realpathSync(projectPath).normalize("NFC");
  } catch {
    return projectPath.normalize("NFC");
  }
}
function projectPathToHash(projectPath) {
  const sanitized = projectPath.replace(/[^a-zA-Z0-9]/g, "-");
  if (sanitized.length <= MAX_SANITIZED_LENGTH) return sanitized;
  let h = 0;
  for (let i = 0; i < projectPath.length; i++)
    h = (h << 5) - h + projectPath.charCodeAt(i) | 0;
  return `${sanitized.slice(0, MAX_SANITIZED_LENGTH)}-${Math.abs(h).toString(36)}`;
}
function getProjectDir(projectPath, claudeDir) {
  return join(getClaudeDir(claudeDir), "projects", projectPathToHash(normalizeProjectPath(projectPath)));
}

// src/transcript-path.ts
import { isAbsolute } from "node:path";
var [checkout, seat, mode] = process.argv.slice(2);
if (!checkout || !seat || !isAbsolute(checkout) || !isAbsolute(seat)) {
  throw new Error("Pass an absolute checkout path and Claude config directory.");
}
var project = getProjectDir(checkout, seat);
var result = mode === "--legacy-cwd" ? { project, legacyCwd: normalizeProjectPath(checkout) } : project;
process.stdout.write(`${JSON.stringify(result)}
`);
