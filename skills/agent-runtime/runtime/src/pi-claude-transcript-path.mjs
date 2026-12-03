// src/transcript-path.ts
import { isAbsolute as isAbsolute2 } from "node:path";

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

// src/transcript-project.ts
import { dirname, isAbsolute, join as join2, relative, sep } from "node:path";
function transcriptProject(cwd, claudeDir, projectKey2) {
  if (!/^[a-f0-9]{64}$/.test(projectKey2)) throw new Error("Invalid Claude project key.");
  return join2(dirname(getProjectDir(cwd, claudeDir)), projectKey2);
}

// src/transcript-path.ts
var [checkout, seat, projectKey] = process.argv.slice(2);
if (!checkout || !seat || !projectKey || !isAbsolute2(checkout) || !isAbsolute2(seat)) {
  throw new Error("Pass an absolute checkout path, Claude config directory and owned project key.");
}
process.stdout.write(`${JSON.stringify(transcriptProject(checkout, seat, projectKey))}
`);
