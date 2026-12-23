"""Read committed workflow lanes for change-class. Exit 3 when no workflow uses them."""

import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile
import tomllib
from collections import defaultdict
from functools import cached_property


class Unreadable(Exception):
    # A shape refusal judges the job's own text and sources at the base, which
    # a lane's reasoned claims describe. Any other refusal, from a tool on this
    # run, from a read of the change itself or from inside the Cargo reader,
    # leaves the job's reads unknown.
    shape = False


class ShapeUnreadable(Unreadable):
    shape = True


class ComputedCommand(ShapeUnreadable):
    pass


class NamedUnreadable(Unreadable):
    # The cause names the input it failed on, so the job's dispatches add nothing.
    def __init__(self, cause, shape):
        super().__init__(cause)
        self.shape = shape


def is_shape(error):
    return isinstance(error, Unreadable) and error.shape


def require(condition, cause):
    if not condition:
        raise Unreadable(cause)


def require_shape(condition, cause):
    if not condition:
        raise ShapeUnreadable(cause)


def command(args, cwd, *, data=None, env=None):
    result = subprocess.run(
        args, cwd=cwd, input=data, capture_output=True, env=env, timeout=45, check=False,
    )
    require(result.returncode == 0, f"{Path(args[0]).name}-exit-{result.returncode}")
    return result.stdout


def under(path, directory):
    return directory == "." or path == directory or path.startswith(directory + "/")


def literal(value):
    return re.fullmatch(r"[A-Za-z0-9_./+-]+", value) and not value.startswith("/")


def node_command_names(line):
    names = set()
    command_position = True
    assignment_unread = False
    lexer = shell_lexer(line, punctuation_chars=";&|")
    start = 0
    try:
        for token in lexer:
            # A separator is a source operator, not a quoted or escaped word.
            # CPython shlex's punctuation mode can read one character ahead.
            # Subtract its pending characters to recover the exact source span.
            end = lexer.instream.tell() - len(lexer._pushback_chars)
            raw = line[start:end].strip(" \t")
            start = end
            if raw.startswith("#"):
                break
            if token in SHELL_COMMAND_SEPARATORS and raw == token:
                command_position = True
            elif command_position:
                if assignment := SHELL_ASSIGNMENT.match(raw):
                    # shlex can split an expansion body into words. Keep reading
                    # package manager names when those words leave the command uncertain.
                    assignment_unread |= bool(SHELL_ASSIGNMENT_EXPANSION.search(raw, assignment.end()))
                    continue
                if token in NODE_COMMANDS:
                    names.add(token)
                command_position = False
            elif assignment_unread and token in {"npm", "pnpm"}:
                names.add(token)
    except ValueError:
        # A trailing backslash can leave the command name in shlex's buffer.
        # The regular reader still refuses the broken physical line.
        if ((command_position and lexer.token in NODE_COMMANDS)
                or (assignment_unread and lexer.token in {"npm", "pnpm"})):
            names.add(lexer.token)
    return names


def shell_lexer(line, punctuation_chars=False):
    lexer = shlex.shlex(line, posix=True, punctuation_chars=punctuation_chars)
    lexer.whitespace_split = True
    lexer.commenters = ""
    return lexer


def shell_tokens(line):
    if line.lstrip(" \t").startswith("#"):
        return []
    try:
        return list(shell_lexer(line))
    except ValueError as error:
        raise ComputedCommand(str(error)) from error


def words(line):
    return literal_words(shell_tokens(line))


def literal_words(tokens):
    if not npm_named_run(tokens) and not all(literal(word) or word == ":" for word in tokens):
        raise ComputedCommand("computed-command")
    return tokens


def reject_vercel(args):
    require(args[:1] != ["vercel"], "opaque-vercel-command")


def lane_invocation(args):
    return len(args) == 3 and args[1] == "--lane" and "/" in args[0]


ACTIONS = r"vanillagreencom/kendex/\.github/actions/change-class@[^\s]+"
LANE_ID = r"[a-z0-9][a-z0-9_-]*"
RENDER = (".agents/", ".claude/", ".codex/", ".pi/")
# kendex parks a switched-off skill's SKILL.md under the second name.
SKILL_MARKERS = ("SKILL.md", "SKILL.md.disabled")
MODULE = re.compile(r"\.(?:[cm]?[jt]s|[jt]sx)$")
# The comment body cannot consume its closing delimiter even on backtracking.
JS_TRIVIA = r"(?:\s|/\*(?:[^*]|\*(?!/))*\*/|//[^\r\n\u2028\u2029]*(?=[\r\n\u2028\u2029]|\Z))*"
JS_REFERENCE = re.compile(r"\b(?:import\b" + JS_TRIVIA + r"(\(" + JS_TRIVIA +
                          r")?|from\b" + JS_TRIVIA + r")")
JS_SPECIFIER = re.compile(r"""(['"])([^'"\\\r\n]+)\1""")
VITEST_STATIC_IMPORT = re.compile(
    r"\s*import\s*\{\s*([A-Za-z_]\w*(?:\s*,\s*[A-Za-z_]\w*)*)\s*,?\s*\}\s*"
)
VITEST_LITERAL = re.compile(
    JS_TRIVIA + r"""(?P<token>'[^'"\\\r\n]*'|"[^'"\\\r\n]*"|[A-Za-z_]\w*|-?\d+(?:\.\d+)?|[{}\[\]:,])"""
)
VITEST_CONFIG_BODY = re.compile(
    JS_TRIVIA + r"(?:import\s*\{\s*defineConfig\s*\}\s*from\s*(['\"])vitest/config\1\s*;?"
    + JS_TRIVIA + r"export\s+default\s+defineConfig\s*\((?P<wrapped>[\s\S]*)\)"
    + r"|export\s+default\s+(?P<plain>\{[\s\S]*\}))" + JS_TRIVIA + r";?" + JS_TRIVIA
)
VITEST_EXTENSIONS = (".mjs", ".js", ".mts", ".ts", ".jsx", ".tsx", ".json")
VITEST_SAFE_BUILTINS = {"node:assert", "node:assert/strict", "node:buffer", "node:events", "node:path",
                        "node:path/posix", "node:path/win32", "node:querystring", "node:string_decoder",
                        "node:url", "node:util", "node:util/types"}
JS_CONFIG = {"jsconfig.json", "tsconfig.json"}
# Vitest 4 looks for these, with any script extension, in its root and then
# each ancestor: any(configFiles, { cwd: root }) in vitest/dist/node.js.
VITEST_CONFIG = ("vitest.config.", "vite.config.")
JS_PACKAGES = {"package.json", "package-lock.json", "pnpm-lock.yaml", "yarn.lock"}
NPM_CI_SCRIPTS = {"preinstall", "install", "postinstall", "prepublish",
                  "preprepare", "prepare", "postprepare", "dependencies"}
# npm's cmd-list.js names these commands and aliases.
# https://github.com/npm/cli/blob/v11.19.1/lib/utils/cmd-list.js
NPM_RUN = {"run", "run-script", "rum", "urn"}
NPM_SCRIPT = {"start", "stop", "restart", "test", "t", "tst", "install-scripts", "rebuild", "rb"}
NPM_CI = {"ci", "clean-install", "ic", "install-clean", "isntall-clean"}
NODE_COMMANDS = {"npm", "pnpm", "vercel"}
SHELL_COMMAND_SEPARATORS = {";", "&", "&&", "|", "||", "|&"}
SHELL_ASSIGNMENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*\+?=")
SHELL_ASSIGNMENT_EXPANSION = re.compile(r"\$[({\[]|[<>]\(|`")
NPM_EVENT = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_.:+-]*")
PNPM_INSTALL_HOOKS = NPM_CI_SCRIPTS | {"pnpm:devPreinstall", "prepublishOnly"}
PNPM_MANIFESTS = {"package.json", "package.json5", "package.yaml"}
PNPM_REGISTRY_PACKAGE = re.compile(r"(?:@[\w.-]+/)?[\w.-]+@\d+\.\d+\.\d+(?:[-+][\w.+-]+)?")
PNPM_REGISTRY_SPEC = re.compile(r"[\w.*+~^<>=| -]+")
PNPM_VERSION = re.compile(r"(?:10|11|12)\.\d+\.\d+")
PNPM_MANIFEST_PIN = re.compile(r"pnpm@(?P<version>[^+]+)(?:\+sha(?:224|256|384|512)\.[0-9a-f]+)?")
# GitHub's standard hosted Ubuntu labels provision a fresh runner.
# https://docs.github.com/en/actions/reference/runners/github-hosted-runners
PNPM_RUNNER = re.compile(r"ubuntu-(?:latest|(?:22|24|26)\.04(?:-arm)?)")
DEPENDENCY_GROUPS = {"dependencies", "devDependencies", "optionalDependencies", "peerDependencies"}
# NODE_OPTIONS accepts the CLI's preload flags, including the -r short form.
# https://nodejs.org/api/cli.html#node_optionsoptions
NODE_PRELOAD = re.compile(
    r"(?:^|\s)(?:--(?:require|import|(?:experimental-)?loader)(?:=|\s+)|-r(?:=|\s+)?)([^\s]+)"
)
# GitHub Actions context property dereferences use this identifier grammar.
# https://docs.github.com/en/actions/reference/workflows-and-actions/contexts
CONTEXT_PROPERTY = r"[A-Za-z_][A-Za-z0-9_-]*"
ENV_PROPERTY = re.compile(rf"\$\{{\{{\s*env\.({CONTEXT_PROPERTY})\s*\}}\}}")
RUNNER_VARIABLE = r"[A-Za-z_][A-Za-z0-9_]*"
STEP_ENV_EXPRESSION = re.compile(
    rf"\$\{{\{{\s*(?:github\.event_name|needs\.{CONTEXT_PROPERTY}\."
    rf"(?:result|outputs\.{CONTEXT_PROPERTY})|matrix\.{CONTEXT_PROPERTY})\s*\}}\}}"
)
# Only these run-step keys are modeled as metadata. Other destinations can
# make the same reference select an input the command reader cannot see.
STEP_ENV_METADATA_KEYS = {"EVENT", "CLASSIFIED", "CHANGED_PATHS", "SHARD"}
PNPM_ENV_KEYS = {"CI", "ENV", "PATH", "BASH_ENV", "HOME", "XDG_CONFIG_HOME", "NODE_OPTIONS"}
PACKAGE_ENV_PREFIXES = ("PNPM_", "NPM_CONFIG_")
CHECKOUT = r"actions/checkout@[^\s]+"
CACHE_RESTORE = r"actions/cache/restore@[^\s]+"
CACHE_ACTION = r"actions/cache(?:/restore)?@[^\s]+"
CACHE_SCRATCH_PATH = re.compile(r"\$\{\{\s*runner\.temp\s*\}\}/(?P<name>[A-Za-z0-9_+-]+)")
CACHE_KEY_PART = re.compile(
    r"[A-Za-z0-9_.+-]+|\$\{\{\s*(?:runner\.(?:os|arch)|"
    r"hashFiles\(\s*'(?P<path>[A-Za-z0-9_./+-]+)'\s*\))\s*\}\}"
)
GITLEAKS_INSTALLER = ".agents/skills/commit-guards/scripts/install-gitleaks"
GITLEAKS_CONTRACT = "# kendex-ci-contract: gitleaks-runner-temp-v1"
GITLEAKS_PATH_SETUP = re.compile(
    rf'(?:\./)?{re.escape(GITLEAKS_INSTALLER)}[ \t]+"\$RUNNER_TEMP/gitleaks"[ \t]*\n'
    r'[ \t]*echo[ \t]+"\$RUNNER_TEMP/gitleaks"[ \t]*>>[ \t]*"\$GITHUB_PATH"'
)
CHECKOUT_EVENT_REFS = {
    "merge_group": "github.sha",
    "push": "github.sha",
    "pull_request": "github.event.pull_request.head.sha",
}
CONDITION_ATOM = r"(?:true|false|null|-?\d+(?:\.\d+)?|'(?:[^']|'')*')"
LITERAL_CONDITION = re.compile(
    CONDITION_ATOM + r"(?:\s*(?:==|!=|<=?|>=?)\s*" + CONDITION_ATOM + r")?"
)
# Each setup action's inputs the reader accepts, ONE_PATH where the input names
# one repository path, PATH_LIST where it names one per line, and the paths the
# action reads unasked. A uses: step runs from the repository root. The
# inputs are the action.yml of actions/setup-node v7.1.0, which reads
# package.json for its package manager cache, and of pnpm/action-setup
# v6.1.1, whose package_json_file and cache_dependency_path default to
# package.json and pnpm-lock.yaml.
ONE_PATH, PATH_LIST = "path", "paths"
PNPM_SETUP = r"pnpm/action-setup@(?:v?\d+(?:\.\d+){0,2}(?:-[A-Za-z0-9.-]+)?|[0-9a-fA-F]{40})"
SETUP_ACTIONS = {
    r"actions/setup-node@[^\s]+": ({"node-version": None, "node-version-file": ONE_PATH, "cache": None,
                                    "package-manager-cache": None,
                                    "cache-dependency-path": PATH_LIST, "check-latest": None,
                                    "architecture": None}, ["package.json"]),
    PNPM_SETUP: ({"version": None, "package_json_file": ONE_PATH, "cache": None,
                  "cache_dependency_path": PATH_LIST, "standalone": None},
                 ["package.json", "pnpm-lock.yaml"]),
}
# A symlink or a submodule: git tracks no entry below either.
LINK_MODES = {"120000", "160000"}
UNAVAILABLE = (Unreadable, OSError, ValueError, TypeError, KeyError, subprocess.TimeoutExpired)
BASH_SHEBANGS = [["#!/usr/bin/env bash"], ["#!/bin/bash"]]
STRICT_MODE = [["set -euo pipefail"], ["set -eu"]]
LANE_TABLE_DISPATCH = """case ${1-} in
--lane) run=$2 ;;
*) exit 2 ;;
esac
for entry in "${lane_table[@]}"; do
name=${entry%%:*}
[ "$name" = "$run" ] || continue
for member in ${entry#*:}; do
case $member in
@*|+host|+isolated) ;;
*) "step_${member//-/_}" ;;
esac
done
done""".splitlines()
# The same dispatch, then the lane's fixture files: each .sh and .py file
# directly in bin/fixtures/LANE/, listed when the lane runs. The list is on
# fd 3, so a fixture that reads stdin cannot consume it.
LANE_FIXTURE_DISPATCH = """case ${1-} in
--lane) run=$2 ;;
*) exit 2 ;;
esac
for entry in "${lane_table[@]}"; do
name=${entry%%:*}
[ "$name" = "$run" ] || continue
for member in ${entry#*:}; do
case $member in
@*|+host|+isolated|*.sh|*.py) ;;
*) "step_${member//-/_}" ;;
esac
done
[ -d "bin/fixtures/$name" ] || continue
fixtures=$(find "bin/fixtures/$name" -mindepth 1 -maxdepth 1 -type f \\( -name '*.sh' -o -name '*.py' \\) | LC_ALL=C sort)
while IFS= read -r fixture <&3; do
case $fixture in
*.sh) bash "$fixture" ;;
*.py) python3 "$fixture" ;;
esac
done 3<<<"$fixtures"
done""".splitlines()
SHELL_KEYWORDS = {
    "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for",
    "function", "if", "in", "select", "then", "time", "until", "while",
}
FORWARD_VERDICTS = re.compile(r'''printf '%s\\n' "\$LANE_VERDICTS"[ \t]*>>[ \t]*"\$GITHUB_OUTPUT"''')
OUTPUT_ID = r"[A-Za-z_][A-Za-z0-9_-]*"
NARROWED_LANES = re.compile(
    rf"\$\{{\{{ steps\.({OUTPUT_ID})\.outputs\.({OUTPUT_ID}) == 'true' && 'false' \|\| "
    rf"steps\.({OUTPUT_ID})\.outputs\.lanes \}}\}}"
)
QUEUE_NARROWING = re.compile(
    r'''(?P<deferred>[A-Za-z_]\w*)=false\n'''
    r'''if \[ "\$(?P<event>[A-Za-z_]\w*)" = pull_request \] && \[ "\$(?P<queue>[A-Za-z_]\w*)" = true \] && '''
    + re.escape('''grep -q '^lane_[a-z0-9_-]*=false$' <<<"$LANE_VERDICTS"; then''')
    + rf'''\n(?P=deferred)=true\n(?:echo 'lane_{LANE_ID}=false'[ \t]*>>[ \t]*"\$GITHUB_OUTPUT"\n)+'''
    r'''fi\necho "queue_deferred=\$(?P=deferred)"[ \t]*>>[ \t]*"\$GITHUB_OUTPUT"'''
)


# A ${...} expansion holding no brace, quote, blank, backslash or operator,
# so its "}" cannot be a word of its own, even where a quote around it
# makes the "${" plain text.
PLAIN_EXPANSION = re.compile(r"\$\{[^{}\s'\"`\\;&|<>()]*\}")


def boundary_unproved(body):
    # An earlier brace can end the function. An open construct can hide the
    # line that is "}" alone and make the next definition look real.
    for line in body:
        if re.search(r"[{}]", PLAIN_EXPANSION.sub("", line)) or line.endswith("\\") or "<<" in line:
            return True
        if line.startswith("#"):
            continue
        # shlex has no Bash rules for ANSI-C quotes or command substitutions.
        if any(marker in line for marker in ("$'", "`", "$(")):
            return True
        try:
            shell_tokens(line)
        except ComputedCommand:
            return True
    return False


def lane_table(lines, lane):
    """The lane's step names, the runner's step bodies, and whether the runner
    also runs the lane's fixture directory."""
    dispatch = next((shape for shape in (LANE_TABLE_DISPATCH, LANE_FIXTURE_DISPATCH)
                     if len(lines) > len(shape) and lines[-len(shape):] == shape), None)
    require_shape(dispatch and lines[0] == "lane_table=(", "unsupported-runner-dispatch")
    fixtures = dispatch is LANE_FIXTURE_DISPATCH
    end = len(lines) - len(dispatch)
    index = 1
    members = {}
    while index < end and lines[index] != ")":
        entry = re.fullmatch(rf'"({LANE_ID}):', lines[index])
        require_shape(entry and entry[1] not in members and '"' in lines[index + 1:end],
                      "unsupported-runner-table")
        close = lines.index('"', index + 1, end)
        selected = []
        for word in " ".join(lines[index + 1:close]).split():
            if re.fullmatch(r"@[A-Za-z0-9_./+*?-]+|\+(?:host|isolated)", word) or (
                fixtures and re.fullmatch(r"[A-Za-z0-9_.-]+\.(?:sh|py)", word)
            ):
                continue
            require_shape(re.fullmatch(LANE_ID, word), "unsupported-runner-member")
            selected.append(word)
        members[entry[1]] = selected
        index = close + 1
    # A lane with no step can still run its fixture files.
    require_shape(index < end and lane in members and (fixtures or members[lane]),
                  "runner-lane-unresolved")
    index += 1
    functions = {}
    while index < end:
        definition = re.fullmatch(r"(step_[a-z0-9_]+)\(\) \{", lines[index])
        require_shape(definition and definition[1] not in functions and "}" in lines[index + 1:end],
                      "unsupported-runner-function")
        close = lines.index("}", index + 1, end)
        # The caller reads only the selected lane's steps, so another step's
        # body must end where this split ends it.
        require_shape(not boundary_unproved(lines[index + 1:close]),
                      f"runner-function-boundary-unproved function={definition[1]}")
        functions[definition[1]] = lines[index + 1:close]
        index = close + 1
    return members[lane], functions, fixtures


def vitest_literal(source):
    cause = "vitest-opaque-config"
    body = VITEST_CONFIG_BODY.fullmatch(source)
    require_shape(body, cause)
    source = body["wrapped"] if body["wrapped"] is not None else body["plain"]
    parts = []
    end = 0
    for match in VITEST_LITERAL.finditer(source):
        require_shape(match.start() == end, cause)
        parts.append(match["token"])
        end = match.end()
    require_shape(re.fullmatch(JS_TRIVIA, source[end:]), cause)

    def unique(pairs):
        result = dict(pairs)
        require_shape(len(result) == len(pairs), cause)
        return result

    # Decode the literal object subset. Quotes, bare keys and trailing commas
    # are the only differences from JSON that this reader accepts.
    encoded = []
    for index, token in enumerate(parts):
        following = parts[index + 1:index + 2]
        if token.startswith(("'", '"')):
            token = json.dumps(token[1:-1])
        elif following == [":"] and re.fullmatch(r"[A-Za-z_]\w*", token):
            token = json.dumps(token)
        elif token == "," and following in (["}"], ["]"]):
            continue
        encoded.append(token)
    try:
        return json.loads(" ".join(encoded), object_pairs_hook=unique)
    except (ValueError, RecursionError) as error:
        raise ShapeUnreadable(cause) from error


def vitest_config(source):
    cause = "vitest-opaque-config"
    config = vitest_literal(source)
    require_shape(isinstance(config, dict) and config.keys() <= {"resolve", "test"}, cause)
    resolve = config.get("resolve", {})
    require_shape(isinstance(resolve, dict) and resolve.keys() <= {"alias", "tsconfigPaths"}, cause)
    aliases = resolve.get("alias", {})
    require_shape(isinstance(aliases, dict) and aliases.keys() <= {"@"}, cause)
    alias = aliases.get("@")
    # Vite resolves /dir against its root before trying a filesystem path.
    require_shape(not aliases or (isinstance(alias, str) and alias.startswith("/")
                  and literal(alias[1:]) and not {"..", "."} & set(alias[1:].split("/"))), cause)
    ts_paths = resolve.get("tsconfigPaths", False)
    require_shape(isinstance(ts_paths, bool), cause)

    def test_settings(test, keys):
        require_shape(isinstance(test, dict) and test.keys() <= keys, cause)
        require_shape(test.get("environment", "node") == "node", cause)
        for key in ("include", "exclude"):
            patterns = test.get(key, [])
            require_shape(isinstance(patterns, list) and all(isinstance(pattern, str)
                          and not pattern.lstrip("!").startswith("/") and ".." not in pattern
                          and "\\" not in pattern for pattern in patterns), cause)
        setup = test.get("setupFiles", [])
        if isinstance(setup, str):
            setup = [setup]
        require_shape(isinstance(setup, list) and all(isinstance(path, str) and literal(path)
                      and path.startswith("./") and ".." not in Path(path).parts for path in setup), cause)
        return set(setup)

    keys = {"name", "environment", "include", "exclude", "setupFiles", "maxWorkers"}
    test = config.get("test", {})
    setup = test_settings(test, keys | {"projects"})
    projects = test.get("projects", [])
    require_shape(isinstance(projects, list), cause)
    for project in projects:
        # Vitest inline projects with extends: true reuse the parent config.
        # A project path, another root or a plugin can read outside this graph.
        require_shape(isinstance(project, dict) and project.keys() <= {"extends", "test"}
                      and project.get("extends") is True, cause)
        setup.update(test_settings(project.get("test", {}), keys))
    return alias, ts_paths, setup


def vitest_tsconfig(source):
    try:
        config = json.loads(source)
    except (ValueError, RecursionError):
        return None
    if not isinstance(config, dict) or config.keys() != {"compilerOptions"}:
        return None
    options = config["compilerOptions"]
    if not isinstance(options, dict) or options.keys() != {"paths"}:
        return None
    paths = options["paths"]
    if not isinstance(paths, dict) or paths.keys() != {"@/*"}:
        return None
    aliases = paths["@/*"]
    if isinstance(aliases, list) and len(aliases) == 1 and isinstance(aliases[0], str):
        target = aliases[0].removesuffix("/*")
        if aliases[0] != target and literal(target) and ".." not in Path(target).parts:
            return target
    return None


def vitest_source(source):
    cause = "vitest-opaque-source"
    # Node's native fetch rejects file URLs (Undici's schemeFetch).
    require_shape(not re.search(r"\b(?:require|eval|Function|globalThis)\b|Snapshot\b|\\u"
                                r"|\bnew\b" + JS_TRIVIA + r"URL\b", source), cause)
    # Process methods can load builtins or change the working directory.
    # import.meta.glob and import.meta.resolve can read outside the graph.
    for symbol, properties in (
        (r"\bprocess\b", r"(?:arch|env|platform|version|versions)\b|cwd\b" + JS_TRIVIA + r"\(\s*\)"),
        (r"\bimport\b" + JS_TRIVIA + r"\." + JS_TRIVIA + r"meta\b", r"(?:env|url)\b"),
    ):
        require_shape(all(re.match(JS_TRIVIA + r"\." + JS_TRIVIA + rf"(?:{properties})",
                                   source[use.end():]) for use in re.finditer(symbol, source)), cause)


class Evidence:
    def __init__(self, repo, authority, compared, head, work, trusted, rendered, event):
        self.repo = Path(repo).resolve()
        self.authority = authority
        self.head = head
        self.work = Path(work).resolve()
        self.trusted = Path(trusted).resolve() if trusted else None
        self.rendered = rendered
        self.compared = compared
        self.event = event
        self.changed = set((self.work / "derived-paths").read_text().split("\0")[:-1])
        self.files = self.tree(authority)

    def git(self, *args):
        return command(["git", *args], self.repo)

    def tree(self, rev):
        rows = self.git("ls-tree", "-rz", rev).decode().split("\0")[:-1]
        return {row.split("\t", 1)[1]: row.split(" ", 1)[0] for row in rows}

    def blob(self, path, rev=None):
        if rev is None:
            require_shape(self.files.get(path) in {"100644", "100755"}, "non-regular-input")
        return self.git("cat-file", "blob", f"{rev or self.authority}:{path}").decode()

    @cached_property
    def checkout(self):
        path = self.work / "graph-base"
        # Use a private checkout and index. Vitest's --changed must see the
        # judged path names as staged changes while reading only base bytes.
        command(["git", "clone", "--quiet", "--shared", "--no-checkout",
                 str(self.repo), str(path)], self.work)
        command(["git", "-c", "core.hooksPath=/dev/null", "checkout", "--quiet",
                 "--detach", self.authority], path)
        return path

    @cached_property
    def head_files(self):
        return self.tree(self.head)

    @cached_property
    def changed_links(self):
        return {path for path in self.changed
                if "120000" in (self.files.get(path), self.head_files.get(path))}

    def relative(self, path):
        return Path(path).resolve().relative_to(self.checkout).as_posix()

    @cached_property
    def base_ownership_read(self):
        return self.owners_at(None)

    @cached_property
    def ownership(self):
        read = self.base_ownership_read
        return {} if isinstance(read, Unreadable) else read

    @cached_property
    def proved_head_ownership(self):
        read = self.owners_at(self.head)
        return {} if isinstance(read, Unreadable) else read

    def owners_at(self, rev):
        path = ".kendex-generated.json"
        operation = "read-blob"
        try:
            source = self.blob(path, rev)
            operation = "parse-inventory"
            inventory = json.loads(source)
            require(isinstance(inventory, list), "invalid-inventory")
            inventory = {
                row if isinstance(row, str) else row["path"] for row in inventory
            }
            path = ".kendex-lock.json"
            operation = "read-blob"
            source = self.blob(path, rev)
            operation = "parse-install-record"
            entries = json.loads(source)["entries"]
            require(isinstance(entries, dict), "invalid-install-record")
            owners = defaultdict(set)
            # A switched-off installation keeps its files on disk, so its
            # record still owns them.
            for key, entry in entries.items():
                require(isinstance(entry, dict), "invalid-install-entry")
                emitted = entry.get("emitted")
                if emitted is None:
                    continue
                # kendex keys an entry KIND:NAME:HARNESS by its declaration.
                # The emitted kind and name can differ by harness: a Codex
                # command is emitted as a skill, possibly renamed.
                kind, _, rest = key.partition(":")
                name, _, harness = rest.rpartition(":")
                require(kind and name and harness, "invalid-install-key")
                package = (entry["sourceRepo"], kind, name)
                for installed_path in inventory:
                    if any(under(installed_path, position) for position in emitted["paths"]):
                        owners[installed_path].add(package)
            return {path: next(iter(packages)) for path, packages in owners.items()
                    if len(packages) == 1}
        except UNAVAILABLE as error:
            cause = "git-timeout" if isinstance(error, subprocess.TimeoutExpired) else str(error)
            return NamedUnreadable(f"opaque-ownership-read operation={operation} path={path} reason={cause}", False)

    def owner(self, path):
        if path in self.files:
            return self.ownership.get(path)
        if self.rendered:
            return self.proved_head_ownership.get(path)
        return None

    def package_path(self, path):
        # A skill's marker keeps it a candidate when its ownership is unreadable.
        return path.startswith(RENDER) or self.owner(path) is not None or any(
            (parent / name).as_posix() in self.files
            for parent in Path(path).parents for name in SKILL_MARKERS
        )

    def shell_reads(self, script, directory, reads, visited):
        invocation = (script, directory)
        if invocation in visited:
            return
        visited.add(invocation)
        reads.add(script)
        for line in self.blob(script).splitlines():
            args = words(line)
            if args:
                self.shell_command(args, directory, reads, visited)

    def lane_dispatch(self, args, directory, reads, visited):
        name, _, lane = args
        try:
            script, passed = self.resolve(directory, name)
            reads.update({script} | passed)
            invocation = (script, directory, lane)
            if invocation in visited:
                return
            visited.add(invocation)
            body = self.blob(script).split("\n")
            require_shape(self.files[script] == "100755" and body[:1] in BASH_SHEBANGS,
                          "unsupported-runner-interpreter")
            lines = [line.strip(" \t") for line in body[1:] if line.strip(" \t")]
            if lines[:1] in STRICT_MODE:
                lines = lines[1:]
            members, functions, fixtures = lane_table(lines, lane)
            for member in members:
                step = "step_" + member.replace("-", "_")
                require_shape(step in functions, f"runner-step-unresolved step={step}")
                body = [args for line in functions[step] if (args := words(line))]
                require_shape(body and all(args[0] not in SHELL_KEYWORDS for args in body),
                              f"unsupported-runner-body step={step}")
                for command in body:
                    self.shell_command(command, directory, reads, visited)
            if fixtures:
                self.lane_fixtures(lane, directory, reads, visited)
        except UNAVAILABLE as error:
            raise NamedUnreadable(
                f"unresolved-lane-dispatch command={shlex.join(args)} reason={error}", is_shape(error),
            ) from error

    def lane_fixtures(self, lane, directory, reads, visited):
        folder, passed = self.checkout_path(directory, f"bin/fixtures/{lane}")
        reads.update(passed)
        # The runner lists the directory when the lane runs, so a path added,
        # removed or changed in it, or a change to the directory itself or an
        # ancestor, reaches the lane.
        reads.update(name for name in self.changed if under(name, folder) or under(folder, name))
        for path, mode in sorted(self.files.items()):
            # find -type f lists regular files and no link.
            if (Path(path).parent.as_posix() != folder or mode not in {"100644", "100755"}
                    or not path.endswith((".sh", ".py"))):
                continue
            # The runner reads the list by line, so it would run each part of
            # a name that holds a newline as a path of its own.
            require_shape("\n" not in path, f"runner-fixture-name-newline folder={folder}")
            require_shape(not path.endswith(".py"), f"runner-fixture-opaque fixture={path}")
            self.shell_reads(path, directory, reads, visited)

    def shell_command(self, args, directory, reads, visited):
        name, *operands = args
        reject_vercel(args)
        if name in {"source", ".", "bash"} and len(operands) == 1:
            require_shape(name == "bash" or "/" in operands[0], "shell-source-uses-path")
            script, passed = self.resolve(directory, operands[0])
            reads.update(passed)
            self.shell_reads(script, directory, reads, visited)
        elif lane_invocation(args):
            require_shape(re.fullmatch(LANE_ID, operands[1]), "invalid-runner-lane")
            self.lane_dispatch(args, directory, reads, visited)
        elif name.startswith("./") and not operands:
            script, passed = self.resolve(directory, name)
            reads.update({script} | passed)
            self.loaded_reads(script, directory, reads, visited)
        elif name == "cat" and operands and all(literal(path) for path in operands):
            for path in operands:
                path, passed = self.resolve(directory, path)
                reads.update({path} | passed)
        elif name == "test":
            require_shape(len(operands) == 2 and operands[0] in {"-f", "-r", "-e"},
                          "unsupported-shell-test")
            path, passed = self.resolve(directory, operands[1])
            reads.update({path} | passed)
            reads.update(name for name in self.changed if under(name, path))
        elif name == "set" and operands in [["-euo", "pipefail"], ["-eu"]]:
            return
        else:
            require_shape(name in {":", "true", "false"} and not operands, "opaque-shell-command")

    def loaded_reads(self, script, directory, reads, visited):
        # A file a tool executes or loads can read any other file. Only a bash
        # or sh script has a reader that follows those reads.
        require_shape(self.files.get(script) == "100755" and self.blob(script).splitlines()[:1]
                      in [*BASH_SHEBANGS, ["#!/bin/sh"]],
                      "unsupported-script-interpreter")
        self.shell_reads(script, directory, reads, visited)

    def resolve(self, directory, path):
        require_shape(literal(path) and not path.startswith("-"), "computed-path")
        return self.checkout_path(directory, path)

    def checkout_path(self, directory, path):
        original = Path(directory) / path
        prefixes = [os.path.normpath(prefix) for prefix in original.parents]
        # Check each original prefix before a later '..' can hide a link.
        for prefix in (os.path.normpath(original), *prefixes):
            require_shape(self.files.get(prefix) not in LINK_MODES, "indirect-path")
        result = os.path.normpath(original)
        require_shape(result not in {"..", "."} and not result.startswith("../"), "path-outside-repo")
        # A kernel walk must enter each directory the path names before a
        # later '..' leaves it, and the result's own existence does not prove
        # that directory exists. The starting directory has its own evidence.
        # The changed paths under those directories are returned apart, for
        # the readers whose tool walks the path that way.
        passed = {name for prefix in prefixes[:len(Path(path).parts) - 1]
                  if not under(result, prefix)
                  for name in self.changed if under(name, prefix)}
        return result, passed

    def working_directory(self, directory, reads):
        # A checkout materializes a directory through its tracked entries, and
        # git tracks none below a link. One absent at both ends, such as a
        # checkout's own path, is the job's shape, and so is one reached
        # through the same links at both ends. One the change adds, removes or
        # swaps with a link leaves the job unread.
        original = Path(directory)
        result = os.path.normpath(original)
        prefixes = {os.path.normpath(prefix) for prefix in (original, *original.parents)}

        def state(files):
            links = frozenset(prefix for prefix in prefixes if files.get(prefix) in LINK_MODES)
            present = any(path.startswith(result + "/") for path in files)
            return ("link" if links else "directory" if present else "absent"), links

        base, head = state(self.files), state(self.head_files)
        reads.update(base[1] | head[1])
        require(base == head, "working-directory-unproved")
        if base[0] == "link":
            self.link_reads(directory, reads)
            raise ShapeUnreadable("indirect-path")
        result, passed = self.resolve(".", directory)
        reads.update(passed)
        require_shape(base[0] == "directory", "working-directory-unproved")
        return result

    def link_reads(self, path, reads):
        """Record links along the base walk, including where the head adds one.
        The head link itself is evidence, so only base targets are followed."""
        parts = list(Path(path).parts)
        current = []
        followed = 0
        while parts:
            part = parts.pop(0)
            if part == "..":
                if not current:
                    # The walk leaves the tree, where the change reaches nothing.
                    return
                current.pop()
                continue
            current.append(part)
            name = "/".join(current)
            if self.files.get(name) not in LINK_MODES:
                if name in self.changed_links:
                    reads.add(name)
                continue
            reads.add(name)
            followed += 1
            # Linux refuses a walk past 40 links. A submodule has no target.
            if self.files[name] == "160000" or followed > 40:
                return
            target = self.blob(name, self.authority)
            if target.startswith("/"):
                return
            current.pop()
            parts = [*Path(target).parts, *parts]
        if followed:
            reads.update(name for name in self.changed if under(name, "/".join(current) or "."))

    def cargo_reads(self, args, directory, reads):
        """Record each input in reads as the reader proves it, and the paths
        Cargo discovers in the scanned packages once the reader succeeds.
        Return the changed paths the reader judged."""
        require(args[:1] in [["test"], ["check"], ["clippy"], ["build"]],
                "unsupported-cargo-command")
        options = args[1:]
        package = None
        workspace = False
        while options:
            option, *options = options
            if option in {"-p", "--package"}:
                require(package is None and options, "unsupported-package-selector")
                package, *options = options
            elif option == "--workspace":
                workspace = True
            else:
                require(option in {"--locked", "--offline", "--all-features",
                                   "--no-default-features", "--all-targets"},
                        "unsupported-cargo-option")

        cwd = self.checkout / directory
        manifests = {}
        require(not (package and workspace), "ambiguous-cargo-package-selection")
        require(not any(re.search(r"(?:^|/)\.cargo/config(?:\.toml)?$", path)
                        for path in self.files), "cargo-config-unresolved")

        def cargo_path(path):
            # Cargo can name a path through a link outside the selected package.
            path = Path(path)
            self.link_reads(path.relative_to(self.checkout), reads)
            return self.relative(path)

        def inventory(manifest=None):
            argv = ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline", "--locked"]
            if manifest:
                argv.extend(["--manifest-path", manifest])
            found = json.loads(command(argv, cwd))
            ids = {entry["id"] for entry in found["packages"]}
            require(ids and len(ids) == len(found["packages"]) and
                    ids == set(found["workspace_members"]), "incomplete-cargo-inventory")
            root = cargo_path(found["workspace_root"])
            workspace_file = "Cargo.toml" if root == "." else root + "/Cargo.toml"
            config = tomllib.loads(self.blob(workspace_file))
            require(not ({"patch", "replace"} & config.keys()), "cargo-source-overrides")
            reads.add(workspace_file)
            reads.add("Cargo.lock" if root == "." else root + "/Cargo.lock")
            for entry in found["packages"]:
                path = cargo_path(entry["manifest_path"])
                self.blob(path)
                manifests[path] = entry
                reads.add(path)
            return found

        reads.update(path for path in self.changed | self.files.keys()
                     if any(part == ".cargo" for part in Path(path).parts)
                     or Path(path).name in {"rust-toolchain", "rust-toolchain.toml", "clippy.toml",
                                             ".clippy.toml"})
        found = inventory()
        defaults = set(found["workspace_default_members"])
        if not workspace and not package:
            current = command(["cargo", "locate-project", "--message-format", "plain"], cwd)
            current = cargo_path(current.decode().strip())
            workspace_manifest = cargo_path(Path(found["workspace_root"]) / "Cargo.toml")
            if current != workspace_manifest and current in manifests:
                defaults = {manifests[current]["id"]}
        roots = [cargo_path(entry["manifest_path"]) for entry in found["packages"]
                 if (entry["name"] == package if package else
                     workspace or entry["id"] in defaults)]
        require(roots and (not package or len(roots) == 1), "cargo-package-unresolved")
        scanned = set()
        # Other evidence also lands in reads, so reads cannot mark a scan.
        scanned_sources = set()
        # Cargo discovers a build script, targets and modules by their place in
        # a package, so the reader takes a path there, which a change can add,
        # as an input it did not read.
        discovered = set()
        pending = roots[:]
        while pending:
            manifest = pending.pop()
            if manifest in scanned:
                continue
            if manifest not in manifests:
                inventory(str(self.checkout / manifest))
            entry = manifests[manifest]
            scanned.add(manifest)
            scope = Path(manifest).parent.as_posix()
            # Canonical target paths can hide the link that selected them.
            reads.update(path for path in self.changed_links if under(path, scope))
            target_dirs = {(Path(scope) / name).as_posix()
                           for name in ("tests", "examples", "benches", "src/bin")}
            # A linked directory can gain its first auto-discovered target.
            for folder in target_dirs:
                self.link_reads(folder, reads)
            for dependency in entry["dependencies"]:
                # Cargo metadata gives a registry or Git dependency no path.
                local = dependency.get("path")
                require(isinstance(local, str), "cargo-external-dependency")
                pending.append(cargo_path(Path(local) / "Cargo.toml"))
            sources = set()
            # Target auto-discovery: src/main.rs, src/bin, tests, examples and
            # benches. https://doc.rust-lang.org/cargo/reference/cargo-targets.html#target-auto-discovery
            module_roots = {(Path(scope) / name).as_posix()
                            for name in ("src", "tests", "examples", "benches")}
            require(entry["targets"], "cargo-targets-unreadable")
            for target in entry["targets"]:
                require(not ({"custom-build", "proc-macro"} & set(target["kind"])),
                        "cargo-opaque-target")
                source = cargo_path(target["src_path"])
                sources.add(source)
                module_roots.add(Path(source).parent.as_posix())
                sources.update(path for path in self.files if path.endswith(".rs") and
                               under(path, Path(source).parent.as_posix()))
            target_sources = sources.copy()
            while sources:
                source = sources.pop()
                if source in scanned_sources:
                    continue
                scanned_sources.add(source)
                reads.add(source)
                rust = self.blob(source)
                # Literal includes and #[path] modules can leave the package tree.
                includes = r'\b(?:(include(?:_str|_bytes)?)\s*!\s*\(\s*|path\s*=\s*)"([^"\\]+)"'
                for macro, target in re.findall(includes, rust):
                    edge, passed = self.resolve(Path(source).parent.as_posix(), target)
                    reads.update(passed)
                    if macro in {"", "include"}:
                        require(under(edge, scope), "cargo-external-module")
                        require(edge in target_sources, "cargo-opaque-source")
                    self.blob(edge)
                    if edge.endswith(".rs"):
                        sources.add(edge)
                    else:
                        reads.add(edge)
                require(not re.search(
                    r"\b(?:include(?:_str|_bytes)?\s*!|path\s*=|(?:env|option_env)\s*!)"
                    r"|\b(?:fs|process|File|Path|PathBuf|Command|extern|unsafe)\b",
                    re.sub(includes, "", rust),
                ), "cargo-opaque-source")
            # A build.rs is discovered when the manifest sets no build key, and
            # a manifest the change adds in the tree can join the workspace.
            # https://doc.rust-lang.org/cargo/reference/manifest.html#the-build-field
            # Cargo follows a link at a target directory and finds targets
            # below it, so a path there is an input whatever its type.
            discovered.update(path for path in self.changed | self.files.keys() if (
                path == (Path(scope) / "build.rs").as_posix()
                or (Path(path).name == "Cargo.toml" and under(path, scope))
                or any(under(path, root) for root in target_dirs)
                or (path.endswith(".rs") and any(under(path, root) for root in module_roots))))
        reads.update(discovered)
        covered = {path for path in self.changed if any(
            under(path, Path(manifest).parent.as_posix()) for manifest in manifests
        )}
        return covered | reads

    def vitest_reads(self, directory, reads):
        """Record each input in reads as the walk proves it. Return the
        changed paths the reader judged."""
        require(self.trusted and command(["git", "rev-parse", "HEAD"], self.trusted)
                .decode().strip() == self.authority, "vitest-install-base-unavailable")
        root = Path(directory)
        config = (root / "vitest.config.ts").as_posix()
        # A different config in the lookup chain can widen test discovery.
        require(not any(
            path != config and Path(path).parent in {root, *root.parents}
            and Path(path).name.startswith((*VITEST_CONFIG, "vitest.workspace."))
            for path in self.files), "vitest-loaded-config")
        paths = {path for path in self.changed if self.files.get(path) in {"100644", "100755"}}
        config_dirs = set()

        def resolves_from(folder):
            # Resolution reads the package and TypeScript config files in a
            # module's directory and its ancestors, so the walk proves them as
            # it reaches the module.
            added = {folder, *folder.parents} - config_dirs
            config_dirs.update(added)
            reads.update(path for path in self.changed if Path(path).parent in added
                         and Path(path).name in JS_PACKAGES | JS_CONFIG)

        def ungraphed(path):
            # A changed file the module graph does not judge: a non-module
            # under the root, or a package file the resolution can read.
            return (under(path, directory) and not MODULE.search(path)) or (
                Path(path).parent in config_dirs and Path(path).name in JS_PACKAGES
            )

        # Vitest discovers tests and Vite its config and env files under the
        # root, and a path there the base lacks could be any of them, so each
        # changed path there is an input before any refusal. So is a config
        # an ancestor holds.
        reads.update(path for path in self.changed if under(path, directory) or (
            Path(path).parent in root.parents and Path(path).name.startswith(VITEST_CONFIG)))
        resolves_from(root)
        alias, ts_paths, setup = (None, False, set())
        if config in self.files:
            alias, ts_paths, setup = vitest_config(self.blob(config))
        ts_config, ts_alias = None, None
        for folder in dict.fromkeys([root, Path(".")]):
            path = (folder / "tsconfig.json").as_posix()
            if path in self.files and (target := vitest_tsconfig(self.blob(path))) is not None:
                ts_config, ts_alias = path, (folder, target)
                break

        def import_path(folder, path):
            # The resolver can refuse a base link before returning its path.
            self.link_reads(folder / path, reads)
            return self.checkout_path(folder, path)[0]

        def import_alias(target, parent):
            if alias:
                folder, replacement = root, alias[1:]
            else:
                require_shape(ts_paths and ts_alias and under(parent.as_posix(), ts_alias[0].as_posix()),
                              "vitest-opaque-import")
                folder, replacement = ts_alias
            suffix = target.removeprefix("@/")
            require_shape(literal(suffix) and not {".", ".."} & set(suffix.split("/")),
                          "vitest-opaque-import")
            path = replacement + "/" + suffix
            imported = import_path(folder, path)
            # Vite tries the bare file, then its default extensions before
            # using package metadata or an index for a directory import.
            # New earlier candidates can redirect the import outside the
            # Vitest root, where discovery does not cover added files.
            if imported not in self.files:
                reads.update({imported} & self.changed)
                # Vite can substitute a TypeScript file for a JS-suffixed
                # import before appending extensions. Only probe extensions
                # when the specifier's final component has no suffix.
                require_shape("." not in Path(suffix).name, "vitest-module-unresolved")
                for extension in VITEST_EXTENSIONS:
                    candidate = import_path(folder, path + extension)
                    if candidate in self.files:
                        return candidate
                    reads.update({candidate} & self.changed)
            return imported

        members = {path for path in self.files if under(path, directory)}
        for path in members:
            if path in {config, ts_config}:
                continue
            name = Path(path).name
            require_shape(not name.startswith((*VITEST_CONFIG, "vitest.workspace.",
                                               "tsconfig", "jsconfig", ".env")) and
                          self.files[path] in {"100644", "100755"}, "vitest-opaque-config")
        # Vitest's getTestDependencies starts at each test file, so its
        # --changed listing does not cover setup modules or their imports.
        # Walk them first and keep all their reads when filtering the rest.
        setup = {self.resolve(directory, path)[0] for path in setup}
        require_shape(all(path in members and MODULE.search(path) for path in setup), "vitest-opaque-config")
        pending = [(path, False) for path in sorted(members - {config}) if MODULE.search(path)]
        pending.extend((path, True) for path in sorted(setup))
        scanned = set()
        package_imports = set()
        while pending:
            path, is_setup = pending.pop()
            if path in scanned:
                continue
            scanned.add(path)
            reads.add(path)
            parent = Path(path).parent
            resolves_from(parent)
            source = self.blob(path)
            if is_setup:
                setup.add(path)
            vitest_source(source)
            for reference in JS_REFERENCE.finditer(source):
                require_shape(not reference[1], "vitest-runtime-import")
                start = reference.end()
                if source[start:start + 1] not in {"'", '"'}:
                    continue
                specifier = JS_SPECIFIER.match(source, start)
                require_shape(specifier, "vitest-computed-import")
                target = specifier[2]
                if target == "vitest":
                    # Namespace access and passed or extracted bindings can
                    # load modules without a Vitest transform edge.
                    line = source.rfind("\n", 0, reference.start()) + 1
                    named = VITEST_STATIC_IMPORT.fullmatch(source[line:reference.start()])
                    require_shape(named, "vitest-runtime-binding")
                    bindings = r"\b(?:" + "|".join(binding.strip() for binding in named[1].split(",")) + r")\b"
                    uses = source[:line] + source[specifier.end():]
                    require_shape(all(re.match(JS_TRIVIA + r"\(", uses[use.end():])
                                      for use in re.finditer(bindings, uses)), "vitest-runtime-binding")
                    continue
                if target in VITEST_SAFE_BUILTINS:
                    continue
                if target.startswith("@/"):
                    require_shape(alias or path.endswith((".ts", ".tsx", ".mts", ".cts")),
                                  "vitest-opaque-import")
                    imported = import_alias(target, parent)
                else:
                    require_shape(target.startswith(("./", "../")) and not re.search(r"[?#]", target),
                                  "vitest-opaque-import")
                    # Vite and Node resolve a specifier by name. A directory
                    # it passes through need not exist.
                    imported = import_path(parent, target)
                # A shape refusal keeps every module the walk resolved, and
                # the package files its resolution reads.
                reads.add(imported)
                resolves_from(Path(imported).parent)
                require_shape(imported in self.files and MODULE.search(imported),
                              "vitest-module-unresolved")
                # Vitest 4's getTestDependencies prunes paths containing
                # node_modules, including regular files and their imports.
                require_shape(is_setup or "node_modules" not in imported,
                              "vitest-import-outside-changed-graph")
                if self.package_path(imported):
                    # Package ownership also needs imports outside Vitest's changed graph.
                    package_imports.add(imported)
                pending.append((imported, is_setup))
        if any(self.package_path(path) for path in self.changed):
            require(all(self.owner(path) for path in package_imports), "vitest-import-owner-unresolved")
        # TypeScript and package resolution can read an ancestor outside
        # the Vitest root, including an ancestor of an imported module.
        require_shape(not any(
            path != ts_config and Path(path).parent in config_dirs and Path(path).name in JS_CONFIG
            for path in self.files
        ), "vitest-inherited-config")
        # No later refusal is a shape refusal, so Vitest's related-test listing
        # alone judges a changed module the walk read.
        reads.difference_update(scanned - package_imports - setup)
        cwd = self.checkout / directory
        upstream = self.trusted / directory / "node_modules"
        binary = upstream / ".bin/vitest"
        require(binary.is_file(), "vitest-install-unavailable")
        if not (cwd / "node_modules").is_symlink():
            (cwd / "node_modules").symlink_to(upstream, target_is_directory=True)
        paths = {path for path in paths if not ungraphed(path)}
        if not paths:
            return self.changed
        # Vitest applies the same exclusion to absolute paths in the scratch
        # checkout. Its location depends on this run's environment.
        require("node_modules" not in str(self.checkout), "vitest-scratch-outside-changed-graph")

        def listing(options, env=None):
            rows = json.loads(command([str(binary), "list", "--filesOnly", "--json", *options],
                                      cwd, env=env))
            require(isinstance(rows, list) and all(isinstance(row, dict) for row in rows),
                    "vitest-incomplete-list")
            # Vitest's formatFilesAsJSON emits a row per project and test file.
            specs = {(row.get("projectName"), self.relative(row["file"])) for row in rows}
            result = {path for _, path in specs}
            require(len(specs) == len(rows) and result <= members, "vitest-invalid-list")
            return result

        full = listing([])
        require(full, "vitest-no-tests")
        index = self.work / "vitest-index"
        env = {**os.environ, "GIT_INDEX_FILE": str(index)}
        command(["git", "read-tree", self.authority], self.checkout, env=env)
        names = b"".join(os.fsencode(path) + b"\0" for path in sorted(paths))
        command(["git", "update-index", "--force-remove", "-z", "--stdin"],
                self.checkout, data=names, env=env)
        # Vitest's GitVCSProvider reads line-delimited names from this index.
        # Git can still quote tabs and backslashes with quotePath disabled.
        command(["git", "config", "--local", "core.quotePath", "false"], self.checkout)
        staged = command(["git", "diff", "--cached", "--name-only"], self.checkout, env=env)
        require(set(staged.split(b"\n")[:-1]) == {os.fsencode(path) for path in paths},
                "vitest-changed-paths-unread")
        selected = listing(["--changed"], env)
        require(selected <= full and (paths & full) <= selected, "vitest-incomplete-related")
        if selected:
            reads.update(paths)
        return self.changed


def yaml_document(source, kind, *, multiple=False):
    # BaseLoader preserves GitHub job IDs such as "on", "no" and "yes".
    import yaml

    class DocumentLoader(yaml.BaseLoader if kind == "workflow" else yaml.SafeLoader):
        pass

    def mapping(loader, node):
        entries = loader.construct_pairs(node, deep=True)
        result = dict(entries)
        require(len(result) == len(entries) and "<<" not in result, f"ambiguous-{kind}")
        return result

    DocumentLoader.add_constructor("tag:yaml.org,2002:map", mapping)
    if kind != "workflow":
        # pnpm's YAML 1.2 booleans exclude YAML 1.1 spellings such as off.
        def boolean(loader, node):
            value = loader.construct_scalar(node)
            return {"true": True, "false": False}.get(value.lower(), value)

        DocumentLoader.add_constructor("tag:yaml.org,2002:bool", boolean)
    try:
        if multiple:
            return list(yaml.load_all(source, Loader=DocumentLoader))
        return yaml.load(source, Loader=DocumentLoader)
    except yaml.YAMLError as error:
        raise Unreadable(f"invalid-{kind}") from error


def classifier_steps(jobs):
    return [(name, step) for name, job in jobs.items() for step in job.get("steps", [])
            if re.fullmatch(ACTIONS, step.get("uses", ""))]


def workflow(evidence):
    identity = os.environ.get("GITHUB_WORKFLOW_REF", "")
    if identity:
        repository = os.environ.get("GITHUB_REPOSITORY", "")
        prefix = repository + "/"
        path = identity[len(prefix):].split("@", 1)[0]
        require(repository and identity.startswith(prefix) and
                re.fullmatch(r"\.github/workflows/[^/@]+\.ya?ml", path),
                "workflow-identity-unreadable")
        if path not in evidence.files and path not in evidence.changed:
            raise SystemExit(3)
        document = yaml_document(evidence.blob(path), "workflow")
        return path, document, classifier_steps(document["jobs"])
    found = []
    for path in sorted(evidence.files):
        if re.fullmatch(r"\.github/workflows/[^/]+\.ya?ml", path):
            source = evidence.blob(path)
            if ".github/actions/change-class@" not in source:
                continue
            document = yaml_document(source, "workflow")
            steps = classifier_steps(document["jobs"])
            if steps:
                found.append((path, document, steps))
    require(len(found) <= 1, "workflow-identity-ambiguous")
    if not found:
        raise SystemExit(3)
    return found[0]


def references(step, key, name, output):
    return step.get(key) == "${{ steps." + name + ".outputs." + output + " }}"


def reads_lane_gate(condition):
    return re.search(r"outputs.*lane_|results.*lane_", condition)


def publishes_lanes(job):
    return any(
        key.startswith("lane_") or reads_lane_gate(value)
        for key, value in job.get("outputs", {}).items()
    ) or any(
        "lane_verdicts" in value
        for step in job.get("steps", [])
        for value in [step.get("run", ""), *step.get("env", {}).values()]
    )


def forwards_verdicts(row, classifier, job_env):
    env = row.get("env", {})
    if not references(env, "LANE_VERDICTS", classifier, "lane_verdicts"):
        return False
    lines = [line.strip() for line in row.get("run", "").strip().splitlines()]
    if not lines or not FORWARD_VERDICTS.fullmatch(lines[0]):
        return False
    if len(lines) == 1:
        return True
    narrowing = QUEUE_NARROWING.fullmatch("\n".join(lines[1:]))
    return bool(narrowing and references(env, narrowing["queue"], classifier, "queue_only") and
                env.get(narrowing["event"], job_env.get(narrowing["event"])) == "${{ github.event_name }}")


def roster(jobs, classifier, step):
    require(not os.environ.get("GITHUB_JOB") or os.environ["GITHUB_JOB"] == classifier,
            "workflow-classifier-mismatch")
    control = jobs[classifier]
    outputs = control["outputs"]
    step_id = step["id"]
    narrowed = NARROWED_LANES.fullmatch(" ".join(outputs.get("lanes", "").split()))
    require(references(outputs, "lanes", step_id, "lanes") or (
        narrowed and narrowed[3] == step_id and
        any(row.get("id") == narrowed[1] for row in control["steps"])
    ), "unmapped-lanes-output")
    emitters = [row["id"] for row in control["steps"]
                if forwards_verdicts(row, step_id, control.get("env", {}))]
    require(len(emitters) == 1, "unsupported-lanes-emitter")
    prefix = "needs." + classifier
    status = re.escape("${{ !cancelled() && ")
    fallback = re.escape("(" + prefix + ".result != 'success' || ")
    # An event test outside the fallback limits the events the job runs on.
    # It leaves what the change reaches, and so the verdict, as it is.
    event_term = r"(?:github\.event_name == '[a-z_]+' && )?"
    read_output = re.escape(prefix + ".outputs.")
    lane_output = read_output + f"lane_({LANE_ID})" + re.escape(" != 'false'")
    ordinary = r"\(" + read_output + "lanes != 'false' && " + lane_output + r"\)\) \}\}"
    gate = re.compile(status + event_term + fallback + ordinary)
    # These OR arms can run the job with a false lane verdict. The jobs
    # accepting them need only the classifier, so they have no gated prerequisites.
    widening_arms = []
    if references(outputs, "change_class", step_id, "change_class"):
        widening_arms.append(re.escape(
            f"(github.event_name == 'merge_group' && {prefix}.outputs.change_class != 'render') || "
        ))
    if "declaration_changed" in outputs:
        widening_arms.append(re.escape(f"{prefix}.outputs.declaration_changed == 'true' || "))
    widened_gate = (
        re.compile(status + fallback + "(?:" + "|".join(widening_arms) + ")" + ordinary)
        if widening_arms else None
    )
    render_skip = None
    if all(references(outputs, key, step_id, key) for key in ("change_class", "lanes_cause")):
        render_skip = re.compile(status + fallback + re.escape(
            f"{prefix}.outputs.change_class != 'render' || {prefix}.outputs.lanes != 'false' || "
            f"{prefix}.outputs.lanes_cause != 'render') }}}}"
        ))
    scan_gate = None
    if narrowed and references(outputs, "change_class", step_id, "change_class") and references(
        outputs, "queue_deferred", emitters[0], "queue_deferred",
    ):
        flags = [key for key in outputs if re.fullmatch(OUTPUT_ID, key) and
                 references(outputs, key, narrowed[1], narrowed[2])]
        if len(flags) == 1:
            flag_output = prefix + ".outputs." + flags[0]
            scan_gate = re.compile(status + fallback + re.escape(
                f"({flag_output} == 'true' && github.event_name == 'merge_group') || "
                f"({flag_output} != 'true' && (({prefix}.outputs.change_class != 'render' && "
                f"{prefix}.outputs.queue_deferred != 'true') || "
            ) + lane_output + r"\)\)\) \}\}")
    lane_by_job = {}
    needs_by_job = {}
    scan_jobs = set()
    independent_jobs = {classifier}
    for name, job in jobs.items():
        needs = job.get("needs", [])
        if isinstance(needs, str):
            needs = [needs]
        require(isinstance(needs, list) and set(needs) <= jobs.keys(), "invalid-job-needs")
        needs_by_job[name] = needs
        condition = " ".join(job.get("if", "").split())
        if condition in {"always()", "${{ always() }}", "!cancelled()", "${{ !cancelled() }}"}:
            independent_jobs.add(name)
        match = gate.fullmatch(condition)
        if not match and widened_gate and needs == [classifier]:
            match = widened_gate.fullmatch(condition)
        if not match and scan_gate:
            match = scan_gate.fullmatch(condition)
            if match:
                scan_jobs.add(name)
        if match:
            lane = match[1]
            require(classifier in needs and references(outputs, "lane_" + lane,
                                                        emitters[0], "lane_" + lane),
                    "unmapped-lane-output")
            lane_by_job[name] = lane
        elif render_skip and needs == [classifier] and render_skip.fullmatch(condition):
            # This job's own gate controls the render skip. It consumes no lane verdict.
            continue
        elif re.search(r"outputs.*(?:lane_|lanes)|results.*lane_", condition) or (
            classifier in needs and condition and name not in independent_jobs
        ):
            raise Unreadable("unsupported-lane-gate")
    # The workflow can close its lanes output on Markdown even when the
    # classifier has no verdicts. Each scan ancestor must stay available.
    pending = {need for name in scan_jobs for need in needs_by_job[name]}
    visited = set()
    while pending:
        job = pending.pop()
        require(job in independent_jobs, f"unsupported-scan-prerequisite job={job}")
        visited.add(job)
        pending.update(set(needs_by_job[job]) - visited)
    require(lane_by_job, "derived-lanes-absent")
    return lane_by_job, needs_by_job


def literal_job_dispatches(job):
    commands = set()
    for step in job.get("steps", []):
        for line in step.get("run", "").splitlines():
            try:
                args = words(line)
            except Unreadable:
                continue
            if lane_invocation(args) and re.fullmatch(LANE_ID, args[2]):
                commands.add(shlex.join(args))
    return sorted(commands)


def env_words(env, scope, *, run_step=False):
    # An absolute or home path can name the checkout from outside it. An
    # option word can join a path to its flag. BASH_ENV's value is one path.
    cause = f"opaque-{scope}-env"
    require(isinstance(env, dict) and all(isinstance(value, str) for value in env.values()),
            cause)
    require("PATH" not in env, f"{cause} key=PATH")
    script = env.get("BASH_ENV", "")
    require(not script or (literal(script) and not script.startswith("-")),
            f"{cause} key=BASH_ENV path={shlex.quote(script)}")
    preloads = set(NODE_PRELOAD.findall(env.get("NODE_OPTIONS", "")))
    expressions = dict.fromkeys(key for key, value in env.items()
                                if run_step and STEP_ENV_EXPRESSION.fullmatch(value))
    for key in expressions:
        require(key in STEP_ENV_METADATA_KEYS, f"{cause} key={key}")
    found = [(scope, key, word, key == "NODE_OPTIONS" and word in preloads)
             for key, value in env.items() if key != "BASH_ENV" and key not in expressions
             for word in re.split(r"[\s=:,;]+", value) if word]
    require(all(literal(word) and not (word.startswith("-") and re.search(r"[/.]", word))
                for _, _, word, _ in found), cause)
    require(preloads <= {word for _, _, word, preload in found if preload}, cause)
    # Context references are not path words. Keep their presence for steps
    # whose execution proof requires an environment without overrides.
    found.extend((scope, key, None, False) for key in expressions)
    return found + ([(scope, "BASH_ENV", script, False)] if script else [])


def input_reads(evidence, inputs, directory, reads, visited):
    for scope, key, word, preload in inputs:
        if word is None:
            continue
        try:
            path, passed = evidence.checkout_path(directory, word)
            reads.update({path} | passed)
            reads.update(name for name in evidence.changed if under(name, path))
            if preload:
                require(path in evidence.files, "node-preload-unresolved")
                evidence.loaded_reads(path, directory, reads, visited)
            elif path in evidence.files and key == "BASH_ENV":
                evidence.shell_reads(path, directory, reads, visited)
            elif path in evidence.files and (evidence.files[path] == "100755" or MODULE.search(path)):
                evidence.loaded_reads(path, directory, reads, visited)
        except UNAVAILABLE as error:
            named = os.path.normpath(Path(directory) / word)
            cause = "opaque-matrix" if scope == "matrix" else f"opaque-{scope}-env"
            raise NamedUnreadable(f"{cause} key={key} path={named} reason={error}", False) from error


def expression(value):
    return value[3:-2].strip() if value.startswith("${{") and value.endswith("}}") else value


def scratch_cache_key_paths(given):
    if (not isinstance(given, dict) or set(given) - {"path", "key"}
            or not all(isinstance(value, str) for value in given.values())
            or not CACHE_SCRATCH_PATH.fullmatch(given.get("path", ""))):
        return None
    key = given.get("key", "")
    parts = list(CACHE_KEY_PART.finditer(key))
    if not parts or "".join(part[0] for part in parts) != key:
        return None
    paths = [part["path"] for part in parts if part["path"] is not None]
    if any(not component or component.endswith(".") for path in paths for component in path.split("/")):
        return None
    return paths


def shell_commands(run):
    # Actions interpolates expressions before Bash parses comments. Keep an
    # interpolated line in the match so a value cannot hide extra commands.
    return "\n".join(line for line in run.split("\n")
                     if not line.lstrip(" \t").startswith("#") or "${{" in line).strip()


def scanner_step(steps, reads):
    installers = [number for number, step in enumerate(steps, 1)
                  if GITLEAKS_PATH_SETUP.fullmatch(shell_commands(step.get("run", "")))]
    if not installers:
        return None
    for step in steps[:installers[-1] - 1]:
        given = step.get("with", {})
        if not (re.fullmatch(CACHE_ACTION, step.get("uses", "")) and isinstance(given, dict)):
            continue
        path = CACHE_SCRATCH_PATH.fullmatch(str(given.get("path", "")).strip())
        if path and path["name"] == "gitleaks":
            reads.add(GITLEAKS_INSTALLER)
            reads.update(scratch_cache_key_paths(given) or ())
            # The restore extracts archive members before the installer can
            # verify the scanner or constrain what this directory adds to PATH.
            raise Unreadable("opaque-gitleaks-cache-restore")
    require(len(installers) == 1, "opaque-gitleaks-path")
    return installers[0]


def require_bounded_runner_inputs(job, variable, scanner, *, unproved_fallback):
    # The runner context supports both property and index syntax. A step's
    # if also accepts an expression without braces.
    # https://docs.github.com/en/actions/reference/workflows-and-actions/contexts
    name = re.escape(variable)
    reference = re.compile(
        rf"'(?:[^']|'')*'|(?P<runner>(?<![\w.-])(?:runner(?![\w-])|"
        rf"vars\s*(?:\.\s*{name}(?![\w-])|\[\s*'{name}'\s*\])))", re.IGNORECASE,
    )

    def reads_runner(value):
        return any(match["runner"] for match in reference.finditer(value))

    def interpolated(values):
        if isinstance(values, str):
            # An expression can contain }} inside a quoted string. Consume
            # complete tokens without backtracking into a quoted string.
            return any(reads_runner(match) for match in re.findall(
                r"\$\{\{((?>'(?:[^']|'')*'|[^'}]+|\}(?!\}))*)\}\}", values,
            ))
        if isinstance(values, dict):
            values = list(values.values())
        return isinstance(values, list) and any(interpolated(value) for value in values)

    opaque_actions = set()
    for number, step in enumerate(job["steps"], 1):
        condition = step.get("if", "")
        if unproved_fallback and isinstance(condition, str) and reads_runner(condition):
            # Bound the workflow's use of the variable, not the action's
            # reads. The opaque action can only be covered by claims.
            action = step.get("uses", "")
            given = step.get("with", {})
            require(re.fullmatch(rf"!\s*vars\s*\.\s*{name}", expression(condition.strip()), re.IGNORECASE)
                    and re.fullmatch(r"[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+@[0-9a-fA-F]{40}", action)
                    and not any(re.fullmatch(pattern, action) for pattern in (CHECKOUT, CACHE_ACTION, *SETUP_ACTIONS))
                    and set(step) <= {"uses", "if", "name", "id", "with", "timeout-minutes"}
                    and isinstance(given, dict)
                    and all(isinstance(value, str) and "${{" not in key and "${{" not in value
                            for key, value in given.items())
                    and not interpolated([step.get("name"), step.get("id")]), "opaque-runner")
            opaque_actions.add(number)
        run = step.get("run", "")
        # GitHub exports runner properties to shell steps as RUNNER_*.
        # https://docs.github.com/en/actions/reference/workflows-and-actions/variables
        if unproved_fallback and isinstance(run, str) and re.search(r"\bRUNNER_[A-Z0-9_]+\b", run):
            require(number == scanner, "opaque-runner")
        metadata_keys = {"if", "name", "id"}
        # The scratch path and cache key do not select repository paths from
        # runner properties. The normal action reader still refuses archive
        # restoration, whose members are not constrained by the input path.
        # https://github.com/actions/toolkit/blob/main/packages/cache/src/internal/tar.ts
        if (re.fullmatch(CACHE_RESTORE, step.get("uses", ""))
                and scratch_cache_key_paths(step.get("with", {})) is not None):
            metadata_keys.add("with")
        require(not interpolated({key: value for key, value in step.items() if key not in metadata_keys}),
                "opaque-runner")
    require(not interpolated([job.get("env", {}), job.get("defaults", {})]), "opaque-runner")
    return opaque_actions


def runner_fallback(runner, fresh_variables):
    if isinstance(runner, str):
        match = re.fullmatch(
            rf"\$\{{\{{\s*vars\.({RUNNER_VARIABLE})\s*\|\|\s*'([^']+)'\s*\}}\}}", runner,
        )
        if match and literal(match[2]):
            variable, label = match.groups()
            # The declaration proves the runner class, not the variable's
            # value or any expression that uses it outside runs-on.
            if variable.upper() in fresh_variables and PNPM_RUNNER.fullmatch(label):
                return variable, label
            return variable, None
    return None, None


def fresh_runner_vars(evidence, settings):
    # Only the reviewed root settings at the base can attest runner freshness.
    path = "kendex.settings.toml"
    if path not in settings or path not in evidence.files:
        return set()
    loader = Path(__file__).resolve().parents[3] / "change-scope/scripts/lib/kendex-env.sh"
    # Reuse the settings grammar without loading lower-precedence files or
    # letting a process environment attest to the runner.
    with tempfile.NamedTemporaryFile(dir=evidence.work, prefix="runner-settings-") as root_settings:
        root_settings.write(evidence.blob(path).encode())
        root_settings.flush()
        value = command([
            "/bin/bash", "-c", '''
. "$1" || exit 1
unset HARNESS_CI_FRESH_RUNNER_VARS
kendex_load_settings_file "$2" -- HARNESS_CI_FRESH_RUNNER_VARS || exit 1
printf '%s' "${HARNESS_CI_FRESH_RUNNER_VARS-}"
''', "read-runner-settings", str(loader), root_settings.name,
        ], evidence.work, env={}).decode()
    names = value.split()
    require(all(re.fullmatch(RUNNER_VARIABLE, name) for name in names), "invalid-fresh-runner-vars")
    return {name.upper() for name in names}


def matrix_words(job, runners, unproved_fallback):
    strategy = job.get("strategy", {})
    require(isinstance(strategy, dict) and set(strategy) <= {"matrix", "fail-fast", "max-parallel"}
            and strategy.get("fail-fast", "true") in ("true", "false")
            and re.fullmatch(r"[0-9]+", strategy.get("max-parallel", "1")), "opaque-matrix")
    matrix = strategy.get("matrix", {})
    require(isinstance(matrix, dict), "opaque-matrix")
    values = defaultdict(list)
    for key, axis in matrix.items():
        require(isinstance(axis, list), "opaque-matrix")
        if key in {"include", "exclude"}:
            for row in axis:
                require(isinstance(row, dict), "opaque-matrix")
                for name, value in row.items():
                    values[name].append(value)
        else:
            values[key].extend(axis)
    require(all(isinstance(value, str) and literal(value) for axis in values.values() for value in axis),
            "opaque-matrix")
    if isinstance(runners, str):
        runners = [runners]
    require(isinstance(runners, list), "opaque-runner")
    for runner in runners:
        require(isinstance(runner, str), "opaque-runner")
        if literal(runner):
            continue
        # The template's fallback only proves the expression's shape. A
        # configured value can choose a runner with different properties.
        if unproved_fallback:
            continue
        reference = re.fullmatch(r"matrix\.([A-Za-z_][A-Za-z0-9_-]*)", expression(runner))
        require(reference and values.get(reference[1]), "opaque-runner")
    return [("matrix", f"matrix.{key}", value, False) for key, axis in values.items() for value in axis]


def declared_lanes(work):
    # ci-lanes.sh is the one reader of the lane file. change-class leaves the
    # base copy here, emptied where the base declares no lane.
    declaration = work / "derived-ci-lanes.conf"
    if not declaration.read_text():
        return set(), set()
    script = '''. "$1" && ci_lanes_read "$2" || exit 2
for index in "${!lane_names[@]}"; do
    printf '%s\\t%s\\n' "${lane_names[$index]}" "${lane_nightly[$index]}"
done'''
    listed = command(["bash", "-c", script, "ci-lanes", str(Path(__file__).with_name("ci-lanes.sh")),
                      str(declaration)], work)
    marks = dict(line.split("\t") for line in listed.decode().splitlines())
    return set(marks), {name for name, nightly in marks.items() if nightly == "true"}


def claimed_paths(work):
    # change-class writes one LANE<TAB>PATH record per changed path a lane's
    # base claim names, each ended by NUL since a path can hold a newline.
    claimed = defaultdict(set)
    for record in (work / "lane-claims").read_text().split("\0")[:-1]:
        lane, path = record.split("\t", 1)
        claimed[lane].add(path)
    return claimed


def job_reads(evidence, job, workflow_env, workflow_words, ordinary, readers, fresh_variables):
    """Fill ordinary with the job's shell reads and readers with one read set
    per graph reader, so a shape refusal keeps what was proved before it.
    Return each graph reader's covered paths."""
    scanner = scanner_step(job["steps"], ordinary)
    runner = job.get("runs-on", "")
    fallback_variable, fresh_runner = runner_fallback(runner, fresh_variables)
    unproved_fallback = fallback_variable is not None and fresh_runner is None
    runner = fresh_runner or runner
    runner_opaque_actions = (require_bounded_runner_inputs(job, fallback_variable, scanner,
                                                          unproved_fallback=unproved_fallback)
                             if fallback_variable is not None else set())
    # Keep fallback run steps pending until the ordinary reader accounts for them.
    pending_runner = {number for number, step in enumerate(job["steps"], 1)
                      if fallback_variable is not None and "run" in step}
    matrix = matrix_words(job, runner, unproved_fallback)
    job_env = job.get("env", {})
    job_words = env_words(job_env, "job")
    inherited = workflow_words + job_words
    job_env_keys = {key.upper() for key in job_env}
    setup_env = {key: value for key, value in workflow_env.items() if key.upper() not in job_env_keys}
    default = job.get("defaults", {}).get("run", {})
    job_keys = {"name", "if", "needs", "runs-on", "timeout-minutes",
                "permissions", "steps", "defaults", "strategy", "env"}
    step_keys = {"id", "name", "uses", "run", "working-directory",
                 "shell", "with", "timeout-minutes", "if", "env"}
    step_inputs = []
    node_lines = {
        (step_number, line_number): names
        for step_number, step in enumerate(job["steps"], 1)
        for line_number, line in enumerate(step.get("run", "").splitlines(), 1)
        if (names := node_command_names(line))
    }
    npm_job = any("npm" in names for names in node_lines.values())
    pnpm_job = any("pnpm" in names for names in node_lines.values())
    # The package-manager proofs rely on fresh runner PATH and global configuration.
    require(not unproved_fallback or not (npm_job or pnpm_job), "opaque-runner")
    runner = str(runner)
    npm_scripts = {}
    pending_pnpm = set()
    npm_checkout = False
    npm_context_error = None
    if set(job) - job_keys or set(default) - {"shell", "working-directory"}:
        npm_context_error = "reason=opaque-job"
    # A literal workflow-level Node version is setup data, not an npm
    # configuration override. Keep all other existing environment checks.
    elif any(scope != "workflow" or key != "NODE_VERSION" or word != setup_env.get(key)
             or not re.fullmatch(r"v?\d+(?:\.\d+){0,2}", word or "")
             for scope, key, word, _ in inherited):
        npm_context_error = "reason=opaque-job-env"
    npm_prefix_error = npm_context_error
    if npm_prefix_error is None and not re.fullmatch(
        r"ubuntu-(?:latest|[0-9]{2}\.[0-9]{2})(?:-arm)?", runner,
    ):
        npm_prefix_error = "reason=opaque-runner"
    for step_number, step in enumerate(job["steps"], 1):
        condition = step.get("if", "true")
        runner_opaque = step_number in runner_opaque_actions
        require(runner_opaque or (isinstance(condition, str)
                                  and LITERAL_CONDITION.fullmatch(expression(condition.strip()))),
                "opaque-step-condition")
        uses_action = "uses" in step
        step_words = env_words(step.get("env", {}), "step", run_step=not uses_action)
        inputs = job_words + step_words if uses_action else inherited + step_words + matrix
        raw_directory = "." if uses_action else step.get("working-directory", default.get("working-directory", "."))
        directory = raw_directory
        step_reads, step_visited = set(), set()
        directory_error = None
        if directory != ".":
            try:
                directory = evidence.working_directory(directory, step_reads)
            except Unreadable as error:
                if inputs:
                    # A relative env value could load code from this directory.
                    raise Unreadable(str(error)) from error
                directory_error = error
        if directory_error is None:
            input_reads(evidence, inherited if runner_opaque else inputs, directory, step_reads, step_visited)
        if runner_opaque:
            require(not any(path in evidence.files or path in evidence.changed for path in step_reads),
                    "opaque-runner")
        pnpm_setup = None
        if step.get("uses", "").startswith("pnpm/action-setup@"):
            # Unsupported setup can install dependencies before the ordinary
            # reader reaches it. Claims cannot substitute for those reads.
            cause = f"opaque-action action={step['uses']}"
            try:
                pnpm_setup = setup_reads(evidence, step, step_reads, setup_env, inherited)
                require(pnpm_setup is not None, cause)
            except ShapeUnreadable as error:
                raise Unreadable(cause) from error
        # Keep known reads at their original step, but check for unreadable
        # code inputs before any earlier refusal can let a claim stand in.
        step_inputs.append((step_words, directory, step_reads, step_visited, directory_error, pnpm_setup))
        npm_directory, npm_directory_error = directory, directory_error
        if npm_job and is_shape(directory_error):
            # Use the same checkout-relative directory proof for GitHub's
            # workspace root with a literal suffix. The ordinary reader
            # still owns the original step refusal and any preceding reads.
            workspace, separator, suffix = directory.partition("/")
            if separator and workspace.startswith("${{") and expression(workspace) == "github.workspace":
                try:
                    npm_directory = evidence.working_directory(suffix, step_reads)
                    npm_directory_error = None
                except Unreadable as error:
                    npm_directory_error = error
        if npm_job and npm_context_error is None:
            try:
                # continue-on-error changes the result of a failed step, not
                # the commands it can execute in the checkout.
                require(not (set(step) - step_keys - {"continue-on-error"}), "opaque-step")
                require(not any(word is not None for _, _, word, _ in step_words), "opaque-step-env")
                if npm_directory_error is not None:
                    raise npm_directory_error
                if uses_action:
                    if checkout_reads_head(evidence, step):
                        npm_checkout |= expression(condition.strip()) == "true"
                    else:
                        require_shape(re.fullmatch(r"actions/setup-node@[^\s]+", step["uses"])
                                      and setup_reads(evidence, step, set(), setup_env, inherited) is not None,
                                      f"opaque-action action={step['uses']}")
                else:
                    require(step.get("shell", default.get("shell", "bash")) == "bash", "unsupported-shell")
            except UNAVAILABLE as error:
                if uses_action and re.fullmatch(CHECKOUT, step["uses"]) and not is_shape(error):
                    raise
                npm_context_error = f"step={step_number} reason={error}"
                npm_prefix_error = npm_prefix_error or npm_context_error
        if step_number == scanner:
            continue
        # A claim-backed refusal can end the regular scan before a script runs.
        for line_number, line in enumerate(step.get("run", "").splitlines(), 1):
            position = (step_number, line_number)
            node_names = node_lines.get(position, ())
            # In particular, a backslash-newline can leave a literal pnpm
            # command with arguments this physical-line reader cannot split.
            if "pnpm" in node_names:
                pending_pnpm.add(position)
            try:
                args = shell_tokens(line)
            except ComputedCommand as error:
                if "npm" in node_names or "vercel" in node_names:
                    raise Unreadable(str(error)) from error
                npm_context_error = npm_context_error or f"step={step_number} reason={error}"
                npm_prefix_error = npm_prefix_error or npm_context_error
                continue
            if args[:1] == ["vercel"] and all(literal(word) or word == ":" for word in args):
                reject_vercel(args)
            if "npm" in node_names and args[:1] != ["npm"]:
                raise Unreadable("computed-command")
            if "vercel" in node_names and args[:1] != ["vercel"]:
                raise Unreadable("computed-command")
            if args[:1] == ["pnpm"]:
                pending_pnpm.add(position)
            if len(args) > 1 and args[0] == "npm":
                options = any(word.startswith("-") for word in args[1:])
                require(not options or args[1:] == ["ci", "--no-audit"], "opaque-npm-options")
                try:
                    literal_words(args)
                except ComputedCommand as error:
                    raise Unreadable(str(error)) from error
                checkout_error = None if npm_checkout else "reason=checkout-unproved"
                if args[1] in NPM_CI:
                    require(len(args) == 2 or args[1:] == ["ci", "--no-audit"], "opaque-npm-invocation")
                    if npm_directory_error is not None and not is_shape(npm_directory_error):
                        raise npm_directory_error
                    context_error = npm_context_error or checkout_error
                    require(context_error is None, f"opaque-npm-prefix {context_error}")
                prefix_error = npm_prefix_error or checkout_error
                command_error, scripts = npm_step_events(evidence, args, npm_directory, prefix_error)
                if scripts is not None:
                    npm_scripts[step_number, line_number] = scripts
                if command_error:
                    reason = f"step={step_number} {command_error}"
                    npm_prefix_error = npm_prefix_error or reason
                    if args[1] not in NPM_CI:
                        # An opaque npm command can change the manifest or
                        # configuration a later install selects.
                        npm_context_error = npm_context_error or reason
            elif args and npm_job and npm_context_error is None:
                # A command the shell reader proves has no unmodelled effects
                # can precede a lifecycle script without changing its PATH.
                parsed = []
                try:
                    parsed = words(line)
                    evidence.shell_command(parsed, npm_directory, set(), set())
                except UNAVAILABLE as error:
                    reason = f"step={step_number} reason={error}"
                    npm_prefix_error = npm_prefix_error or reason
                    # A literal Bash echo writes to stdout and cannot select
                    # another project. Its ordinary shape refusal still stands.
                    if parsed[:1] != ["echo"]:
                        npm_context_error = reason
    try:
        require_shape(set(job) <= job_keys, "opaque-job")
        require_shape(set(default) <= {"shell", "working-directory"}, "unsupported-job-default")
        return read_job_steps(evidence, job["steps"], step_inputs, step_keys, default,
                              inherited, setup_env, npm_scripts, pending_pnpm, node_lines, ordinary,
                              readers, scanner, bool(PNPM_RUNNER.fullmatch(runner)),
                              runner_opaque_actions, pending_runner, fresh_runner is not None)
    except Unreadable as error:
        # Claims can describe a refused shape only after the runner and
        # pnpm inputs have reached their readers.
        if (pending_runner or pending_pnpm) and is_shape(error):
            if isinstance(error, NamedUnreadable):
                raise NamedUnreadable(str(error), False) from error
            raise Unreadable(str(error)) from error
        # Main retains jobs that invoke npm scripts. Narrow that result only
        # when the ordinary readers finish the whole job.
        if npm_scripts and is_shape(error):
            raise Unreadable(f"opaque-npm-job reason={error}") from error
        if scanner is not None and is_shape(error):
            raise Unreadable(str(error)) from error
        raise


def read_job_steps(evidence, steps, step_inputs, step_keys, default, inherited, setup_env, npm_scripts,
                   pending_pnpm, node_lines, ordinary, readers, scanner, hosted_ubuntu,
                   runner_opaque_actions, pending_runner, proved_fallback):
    covered = []
    visited = set()
    opaque_action = None
    npm_shape = None
    pnpm_shape = None
    proved_checkout = False
    pnpm_setup = None
    for step_number, (step, inputs) in enumerate(zip(steps, step_inputs), 1):
        step_words, directory, step_reads, step_visited, directory_error, setup = inputs
        require_shape(set(step) <= step_keys, "opaque-step")
        if "uses" in step:
            require(step_number != scanner, "opaque-gitleaks-path reason=step-context")
            ordinary.update(step_reads)
            visited.update(step_visited)
            if step_number in runner_opaque_actions:
                opaque_action = step["uses"]
            elif checkout_reads_head(evidence, step):
                proved_checkout = not step_words and (
                    proved_checkout or expression(step.get("if", "true").strip()) == "true"
                )
            else:
                if setup is None and setup_reads(evidence, step, ordinary, setup_env, inherited) is None:
                    opaque_action = step["uses"]
                elif scanner is not None and setup_can_restore(step):
                    raise Unreadable("opaque-gitleaks-path reason=cache-capable-setup")
                elif setup is not None:
                    pnpm_setup = (setup if proved_checkout and not step_words
                                  and expression(step.get("if", "true").strip()) == "true" else None)
            continue
        require_shape(step.get("shell", default.get("shell", "bash")) == "bash",
                      "unsupported-shell")
        ordinary.update(step_reads)
        if directory_error is not None:
            raise directory_error
        visited.update(step_visited)
        if step_number == scanner:
            require(proved_checkout and opaque_action is None and npm_shape is None,
                    "opaque-gitleaks-path reason=unproved-prefix")
            require(directory == "." and "with" not in step
                    and step.get("shell", default.get("shell")) == "bash"
                    and expression(step.get("if", "true").strip()) == "true"
                    and not inherited and not step_words, "opaque-gitleaks-path reason=step-context")
            verified_scanner_reads(evidence, ordinary)
            pending_runner.discard(step_number)
            continue
        lines = step["run"].splitlines()
        for line_number, line in enumerate(lines, 1):
            node_line = bool({"npm", "vercel"}.intersection(node_lines.get((step_number, line_number), ())))
            if npm_shape and not node_line:
                continue
            try:
                args = words(line)
            except ComputedCommand as error:
                if node_line:
                    raise Unreadable(str(error)) from error
                # Claims can cover the computed command on a proved runner.
                # Keep any later command or run step pending.
                if proved_fallback and not shell_commands("\n".join(lines[line_number:])):
                    pending_runner.discard(step_number)
                raise
            if not args:
                continue
            if args[0] == "cargo":
                readers.append(set())
                try:
                    covered.append(evidence.cargo_reads(args[1:], directory, readers[-1]))
                except Unreadable as error:
                    # A refusal drops every read the Cargo reader made, so no
                    # claim stands in for what it could not rule out.
                    raise Unreadable(str(error)) from error
            elif args in (["vitest", "run"], ["./node_modules/.bin/vitest", "run"],
                          ["npx", "--no-install", "vitest", "run"]):
                readers.append(set())
                try:
                    covered.append(evidence.vitest_reads(directory, readers[-1]))
                except ShapeUnreadable as error:
                    # An incomplete import walk cannot rule out pending links,
                    # including candidates Vite normalizes or probes by suffix.
                    if evidence.changed_links - readers[-1]:
                        raise Unreadable(f"vitest-changed-links-unread reason={error}") from error
                    raise
            elif args[0] == "pnpm":
                pending_pnpm.remove((step_number, line_number))
                env_keys = {key.upper() for scope, key, word, _ in inherited + step_words
                            if not (scope == "workflow" and key == "PNPM_VERSION" and pnpm_setup is not None
                                    and word == setup_env.get(key) == pnpm_setup.get("version")
                                    and PNPM_VERSION.fullmatch(word or ""))}
                try:
                    pnpm_reads(evidence, args, directory, ordinary, env_keys,
                               hosted_ubuntu and proved_checkout and opaque_action is None, pnpm_setup)
                except ShapeUnreadable as error:
                    pnpm_shape = pnpm_shape or error
                # Preserve the first shape and its known reads, after later
                # pnpm commands have had the opportunity to refuse outright.
                if pnpm_shape and not pending_pnpm:
                    raise pnpm_shape
            elif args[0] == "npm":
                # npm ci can populate the .bin paths pnpm scripts search.
                require(not pending_pnpm or len(args) < 2 or args[1] not in NPM_CI,
                        "opaque-pnpm-prefix reason=npm-installed-bin")
                env_keys = {key.upper() for _, key, _, _ in inherited + step_words}
                try:
                    node_reads(evidence, args, directory, ordinary, env_keys)
                    if script := npm_scripts.get((step_number, line_number)):
                        scripts, events = script
                        npm_script_reads(evidence, directory, ordinary, scripts, events)
                except Unreadable as error:
                    if not is_shape(error):
                        raise
                    # A later install can expose unproved lock inputs.
                    npm_shape = npm_shape or error
            else:
                evidence.shell_command(args, directory, ordinary, visited)
        if npm_shape is None:
            pending_runner.discard(step_number)
    if npm_shape:
        raise npm_shape
    if pnpm_shape:
        raise pnpm_shape
    require(not pending_runner, "opaque-runner")
    require_shape(not runner_opaque_actions, "opaque-runner")
    require_shape(opaque_action is None, f"opaque-action action={opaque_action}")
    return covered


def setup_can_restore(step):
    inputs = step.get("with", {})
    if inputs.get("cache", "false").strip().lower() != "false":
        return True
    # setup-node defaults automatic npm caching to on. An explicit cache of
    # "false" fails package-manager lookup before the action can restore.
    # https://github.com/actions/setup-node/blob/v7.1.0/src/main.ts
    # https://github.com/actions/setup-node/blob/v7.1.0/src/cache-restore.ts
    return (step["uses"].startswith("actions/setup-node@")
            and inputs.get("package-manager-cache", "true").strip().lower() != "false")


def verified_scanner_reads(evidence, reads):
    path = GITLEAKS_INSTALLER
    reads.add(path)
    require(evidence.files.get(path) == "100755", "opaque-gitleaks-path reason=installer-ownership")
    ownership = evidence.base_ownership_read
    if isinstance(ownership, Unreadable):
        raise ownership
    require(ownership.get(path) == ("vanillagreencom/kendex", "skill", "commit-guards"),
            "opaque-gitleaks-path reason=installer-ownership")
    require(evidence.blob(path).splitlines()[:2] == ["#!/usr/bin/env bash", GITLEAKS_CONTRACT],
            "opaque-gitleaks-path reason=installer-contract")
    require(not evidence.changed & {path, ".kendex-generated.json", ".kendex-lock.json"},
            "opaque-gitleaks-path reason=changed-installer-input")
    # Check committed checkout attributes against the same base as the marker.
    # https://git-scm.com/docs/git-check-attr
    attributes = ("filter", "working-tree-encoding", "eol")
    fields = evidence.git("check-attr", f"--source={evidence.authority}", "-z", *attributes,
                          "--", path).decode().split("\0")
    require(len(fields) == 3 * len(attributes) + 1 and fields[-1] == ""
            and all(fields[index:index + 2] == [path, attribute]
                    and fields[index + 2] in ({"unspecified", "unset", "lf"} if attribute == "eol"
                                              else {"unspecified", "unset"})
                    for index, attribute in zip(range(0, len(fields) - 1, 3), attributes)),
            "opaque-gitleaks-path reason=installer-attributes")


def checkout_reads_head(evidence, step):
    if not re.fullmatch(CHECKOUT, step["uses"]):
        return False
    given = step.get("with", {})
    if not isinstance(given, dict) or not set(given) <= {"persist-credentials", "fetch-depth", "ref"}:
        return False
    ref = given.get("ref")
    if ref is not None:
        event_ref = CHECKOUT_EVENT_REFS.get(evidence.event)
        supported = ref == evidence.head or (
            event_ref and ref.startswith("${{") and expression(ref) == event_ref
            and (event_ref != "github.sha" or os.environ.get("GITHUB_SHA", evidence.head) == evidence.head)
        )
        require(supported, "opaque-checkout-ref")
    require(all(isinstance(value, str) and "${{" not in value
                for key, value in given.items() if key != "ref"), "opaque-checkout-input")
    return True


def setup_reads(evidence, step, reads, workflow_env, inherited):
    """Record a supported setup action's reads and return its resolved inputs."""
    accepted = [value for pattern, value in SETUP_ACTIONS.items() if re.fullmatch(pattern, step["uses"])]
    given = step.get("with", {})
    if not accepted or not isinstance(given, dict) or not set(given) <= accepted[0][0].keys():
        return None
    inputs, paths = accepted[0]
    cause = f"opaque-action action={step['uses']}"
    resolved = {}
    step_env_keys = {key.upper() for key in step.get("env", {})}
    for key, value in given.items():
        require(isinstance(value, str), cause)
        if "${{" in value:
            reference = ENV_PROPERTY.fullmatch(value)
            require(reference is not None and reference[1].upper() not in step_env_keys and
                    sum(name.upper() == reference[1].upper() for name in workflow_env) == 1, cause)
            value = workflow_env.get(reference[1], "")
            require(literal(value), cause)
        resolved[key] = value
    given = resolved
    # The action trims an input. A one-path input names one file whatever
    # it holds, so a newline in it is no list.
    paths = paths + [line.strip() for key, value in given.items() if inputs[key] == PATH_LIST
                     for line in value.splitlines() if line.strip()]
    paths += [value.strip() for key, value in given.items() if inputs[key] == ONE_PATH]
    if not all(literal(path) and not path.startswith("-") for path in paths):
        return None
    for path in paths:
        path, passed = evidence.checkout_path(".", path)
        reads.update({path} | passed)
        reads.update(name for name in evidence.changed if under(name, path))
    if step["uses"].startswith("actions/setup-node@") and not setup_can_restore(step):
        # setup-node probes npm and Yarn before checking either cache input.
        # npm can load another config and Yarn can delegate to project code.
        # https://github.com/actions/setup-node/blob/v7.1.0/src/util.ts
        # https://github.com/npm/cli/blob/v11.19.1/workspaces/config/lib/index.js
        # https://github.com/yarnpkg/yarn/blob/v1.22.22/src/cli/index.js
        configs = {".npmrc", ".yarnrc", ".yarnrc.yml"}
        reads.update(configs)
        for files in (evidence.files, evidence.head_files):
            config = next((path for path in files if path.lower() in configs), None)
            if config is not None:
                reads.add(config)
                raise Unreadable(f"opaque-node-setup reason=package-manager-config path={config}")
        env_keys = step_env_keys | {key.upper() for _, key, _, _ in inherited}
        for key in sorted(env_keys):
            require(key not in {"HOME", "USERPROFILE", "XDG_CONFIG_HOME"}
                    and not key.startswith(("NPM_CONFIG_", "YARN_")),
                    f"opaque-node-setup reason=package-manager-env key={key}")
    version_file = given.get("node-version-file", "").strip()
    if version_file and evidence.files.get(os.path.normpath(version_file)) in {"100644", "100755"}:
        try:
            manifest = json.loads(evidence.blob(os.path.normpath(version_file)))
        except ValueError:
            manifest = None
        # setup-node v7.1.0 src/util.ts follows volta.extends to another
        # file where the manifest names no Node version itself.
        volta = manifest.get("volta") if isinstance(manifest, dict) else None
        if isinstance(volta, dict) and volta.get("extends"):
            return None
    return given


def npm_lock(evidence, folder):
    return next((folder / name for name in ("npm-shrinkwrap.json", "package-lock.json")
                 if (folder / name).as_posix() in evidence.files), None)


def npm_dependency_scripts(locked):
    packages = locked.get("packages")
    return isinstance(packages, dict) and any(
        name and isinstance(entry, dict) and entry.get("hasInstallScript")
        for name, entry in packages.items()
    )


def npm_named_run(args):
    return (len(args) == 3 and args[0] == "npm" and args[1] in NPM_RUN
            and NPM_EVENT.fullmatch(args[2]))


def npm_step_events(evidence, args, directory, prefix_error):
    """Check install hazards and select scripts for the ordinary reader.

    Return a PATH refusal for subsequent commands and the scripts this
    invocation must prove as part of a complete job read."""
    verb = args[1]
    require(verb not in NPM_SCRIPT, "opaque-npm-script")
    folder = Path(directory)
    if verb in NPM_RUN and len(args) > 2:
        require(npm_named_run(args), "opaque-npm-script")
        require(prefix_error is None, f"opaque-npm-prefix {prefix_error}")
        try:
            scripts = npm_project(evidence, folder)
        except ShapeUnreadable as error:
            raise Unreadable(f"opaque-npm-script reason={error}") from error
        event = args[2]
        require(scripts.get(event), "opaque-npm-script")
        return None, (scripts, (f"pre{event}", event, f"post{event}"))
    if verb not in NPM_CI:
        return "reason=opaque-npm-command", None

    try:
        scripts = npm_project(evidence, folder)
    except ShapeUnreadable as error:
        npm_unselected_install(evidence, folder)
        return f"path={directory} reason={error}", None
    # A standalone manifest selects this directory. Only its lock describes
    # the install, even though later scripts also search ancestor .bin paths.
    packages = npm_project_lock(evidence, folder)
    events = scripts.keys() & NPM_CI_SCRIPTS
    if events:
        require(prefix_error is None, f"opaque-npm-prefix {prefix_error}")
        require(packages is not None and len(packages) == 1, "opaque-npm-installed-bin")
        return None, (scripts, sorted(events))
    if packages is None:
        return f"path={directory} reason=opaque-npm-lock", None
    if len(packages) > 1:
        return f"path={directory} reason=opaque-npm-installed-bin", None
    return None, None


def npm_project_lock(evidence, folder):
    require((folder / "binding.gyp").as_posix() not in evidence.files, "opaque-npm-binding")
    lock = npm_lock(evidence, folder)
    return npm_install_reads(evidence, lock) if lock else None


def npm_unselected_install(evidence, folder):
    # Keep the install hazards that a claim cannot replace when the project
    # prefix is uncertain. The ordinary scan still owns the shape refusal.
    for project in (folder, *folder.parents):
        npm_project_lock(evidence, project)
        manifest = (project / "package.json").as_posix()
        if manifest in evidence.files:
            try:
                scripts = npm_json(evidence, manifest).get("scripts", {})
            except ShapeUnreadable:
                scripts = {}
            require(not isinstance(scripts, dict) or not (scripts.keys() & NPM_CI_SCRIPTS),
                    f"opaque-npm-prefix path={project} reason=npm-project-unproved")


def npm_script_reads(evidence, directory, reads, scripts, events):
    try:
        # npm prepends node_modules/.bin in the project and every ancestor.
        # Those entries also affect commands inside the script and /usr/bin/env
        # shebangs. See npm/run-script lib/set-path.js.
        for folder in (Path(directory), *Path(directory).parents):
            modules = (folder / "node_modules").as_posix()
            bins = modules + "/.bin"
            require(evidence.files.get(modules) not in LINK_MODES
                    and not any(under(path, bins) for path in evidence.files),
                    f"opaque-npm-bin path={bins}")
            reads.update(path for path in evidence.changed if path == modules or under(path, bins))

        visited = set()
        for event in events:
            script = scripts.get(event, "")
            require(isinstance(script, str) and "\n" not in script and "\r" not in script,
                    "opaque-npm-script")
            args = words(script)
            if args:
                evidence.shell_command(args, directory, reads, visited)
    except UNAVAILABLE as error:
        # A reasoned claim cannot supply evidence about which code npm runs.
        if isinstance(error, ComputedCommand):
            raise Unreadable("opaque-npm-script reason=computed-command") from error
        if is_shape(error):
            raise Unreadable(f"opaque-npm-script reason={error}") from error
        raise


def node_inputs(evidence, folder, reads):
    folders = {folder, *folder.parents}
    config_names = {*JS_PACKAGES, "pnpm-workspace.yaml", ".npmrc", "npm-shrinkwrap.json"}
    reads.update(name for name in evidence.changed if Path(name).parent in folders and (
        Path(name).name in config_names or Path(name).name.startswith(".pnpmfile.")))
    manifest_path = (folder / "package.json").as_posix()
    reads.add(manifest_path)
    return manifest_path


def pnpm_reads(evidence, args, directory, reads, env_keys, proved_context, setup):
    folder = Path(directory)
    manifest_path = node_inputs(evidence, folder, reads)
    cause = f"pnpm-config-unread path={manifest_path} reason=dependency-builds-unproved"
    command = args[1:]
    installing = command[:1] in (["install"], ["i"])
    if installing:
        options = command[1:]
        require_shape(set(options) <= {"--frozen-lockfile", "--ignore-scripts"}, cause)
    else:
        options = []
        require_shape(command == ["test"]
                      or (len(command) == 2 and command[0] == "run" and NPM_EVENT.fullmatch(command[1]))
                      or (len(command) >= 2 and command[0] == "exec"), cause)

    lock_path = (folder / "pnpm-lock.yaml").as_posix()
    workspace_path = (folder / "pnpm-workspace.yaml").as_posix()
    paths = evidence.files.keys() | evidence.changed
    configs = {path for path in paths if Path(path).parent in {folder, *folder.parents}
               and (Path(path).name.startswith((".pnpmfile.", "pnpm-lock."))
                    or Path(path).name in {*PNPM_MANIFESTS, ".npmrc", "pnpm-workspace.yaml", "binding.gyp"})}
    reads.update(configs & evidence.changed)
    require(proved_context
            and not env_keys & PNPM_ENV_KEYS
            and not any(key.startswith(PACKAGE_ENV_PREFIXES) for key in env_keys), cause)
    binding = (folder / "binding.gyp").as_posix()
    require_shape(not (configs & (evidence.files.keys() - {manifest_path, lock_path, workspace_path, binding})), cause)
    try:
        manifest = npm_json(evidence, manifest_path)
        workspace = pnpm_document(evidence, workspace_path) if workspace_path in evidence.files else {}
        locks = pnpm_document(evidence, lock_path, multiple=True)
    except ShapeUnreadable as error:
        raise ShapeUnreadable(cause) from error

    # The default workspace glob follows directory links when finding manifests.
    # https://github.com/pnpm/pnpm/blob/v12.15.0/pnpm11/workspace/projects-reader/src/findPackages.ts
    require_shape(set(workspace) <= {"packages", "allowBuilds", "onlyBuiltDependencies", "verifyDepsBeforeRun"}
                  and "pnpm" not in manifest, cause)
    workspace_packages = workspace.get("packages")
    require_shape(workspace_packages in (None, [], ["."]), cause)
    if workspace_path in evidence.files and workspace_packages is None:
        manifest_inputs = {path for path in paths if path != manifest_path and under(path, directory)
                           and (Path(path).name in PNPM_MANIFESTS or evidence.files.get(path) in LINK_MODES
                                or evidence.head_files.get(path) in LINK_MODES)}
        reads.update(manifest_inputs & evidence.changed)
        require_shape(not (manifest_inputs & evidence.files.keys()), cause)

    version = pnpm_effective_version(evidence, setup, manifest, cause)
    require(len(locks) in {1, 2}, cause)
    if len(locks) == 2:
        try:
            pnpm_boot_lock(locks[0], version, cause)
        except ShapeUnreadable as error:
            raise Unreadable(cause) from error
    packages = pnpm_registry_lock(locks[-1], manifest, cause)
    # An earlier install's options do not apply to a later implicit install.
    # https://pnpm.io/settings/build#verifydepsbeforerun
    if "--ignore-scripts" not in options and (installing or workspace.get("verifyDepsBeforeRun") is not False):
        allowed = workspace.get("allowBuilds", {})
        require_shape(isinstance(allowed, dict) and all(value is False for value in allowed.values())
                      and workspace.get("onlyBuiltDependencies", []) == []
                      and not any(entry.get("requiresBuild") for entry in packages)
                      and not PNPM_INSTALL_HOOKS & manifest.get("scripts", {}).keys()
                      and binding not in evidence.files, cause)
    if not installing:
        pnpm_script_reads(evidence, command, directory, reads, manifest.get("scripts", {}), packages)


def pnpm_manifest_version(manifest, cause):
    legacy = manifest.get("packageManager")
    if "packageManager" in manifest:
        pin = PNPM_MANIFEST_PIN.fullmatch(legacy) if isinstance(legacy, str) else None
        require(pin is not None, cause)
        legacy = pin["version"]
    engines = manifest.get("devEngines", {})
    require(isinstance(engines, dict), cause)
    manager = engines.get("packageManager")
    if "packageManager" in engines:
        require(isinstance(manager, dict) and set(manager) <= {"name", "version", "onFail"}
                and manager.get("name") == "pnpm" and isinstance(manager.get("version"), str)
                and manager.get("onFail", "download") in ("download", "error", "warn", "ignore"), cause)
        require(legacy is None or manager["version"] == legacy, cause)
        return manager["version"]
    return legacy


def pnpm_effective_version(evidence, setup, manifest, cause):
    # The action may read a custom manifest while pnpm selects its own CLI from
    # the working project's packageManager or devEngines.packageManager.
    # https://github.com/pnpm/action-setup/blob/73e46992e05b19abd31f2f3c20e0e7370d762115/src/install-pnpm/run.ts
    require(setup is not None, cause)
    path = os.path.normpath(setup.get("package_json_file", "package.json").strip())
    require(path.endswith(".json"), cause)
    try:
        setup_manifest = npm_json(evidence, path) if path in evidence.files else {}
    except ShapeUnreadable as error:
        raise Unreadable(cause) from error
    setup_pin = pnpm_manifest_version(setup_manifest, cause)
    project_pin = pnpm_manifest_version(manifest, cause)
    version = setup.get("version", "").strip() or setup_pin
    # pnpm 10 made dependency builds opt-in.
    # https://github.com/pnpm/pnpm/releases/tag/v10.0.0
    require(version is not None and PNPM_VERSION.fullmatch(version)
            and setup_pin in (None, version) and project_pin in (None, version), cause)
    return version


def pnpm_document(evidence, path, *, multiple=False):
    source = evidence.blob(path)
    try:
        document = yaml_document(source, "pnpm-config", multiple=multiple)
    except (Unreadable, TypeError) as error:
        raise ShapeUnreadable("invalid-pnpm-config") from error
    documents = document if multiple else [document]
    # pnpm recognizes the boot block only with an explicit leading separator.
    # https://github.com/pnpm/pnpm/blob/v12.15.0/pnpm11/lockfile/fs/src/yamlDocuments.ts
    require(len(documents) < 2 or source.replace("\r\n", "\n").startswith("---\n"), "invalid-pnpm-config")
    require_shape(all(isinstance(entry, dict) for entry in documents), "invalid-pnpm-config")
    return document


def pnpm_lock_entries(lock, cause):
    importers = lock.get("importers", {})
    packages = lock.get("packages", {})
    snapshots = lock.get("snapshots", {})
    require_shape(lock.get("lockfileVersion") in ("9.0", 9.0)
                  and isinstance(importers, dict) and set(importers) <= {"."}
                  and isinstance(packages, dict) and isinstance(snapshots, dict)
                  and not lock.get("patchedDependencies") and not lock.get("pnpmfileChecksum"), cause)
    for name, entry in packages.items():
        resolution = entry.get("resolution") if isinstance(entry, dict) else None
        require_shape(isinstance(name, str) and PNPM_REGISTRY_PACKAGE.fullmatch(name)
                      and isinstance(resolution, dict) and set(resolution) == {"integrity"}
                      and isinstance(resolution["integrity"], str) and bool(resolution["integrity"]), cause)
    for key, entry in snapshots.items():
        # Peer suffixes qualify the snapshot key. Its unpacked package and
        # each installed dependency edge still resolve through registry data.
        require_shape(isinstance(key, str) and key.split("(", 1)[0] in packages
                      and re.fullmatch(r"[^()]+(?:\([A-Za-z0-9_@./+()-]+\))?", key)
                      and isinstance(entry, dict), cause)
        pnpm_lock_edges(entry, snapshots, cause)
    return importers, packages, snapshots


def pnpm_lock_edges(entry, snapshots, cause, *, importer=False):
    for field in DEPENDENCY_GROUPS & entry.keys():
        dependencies = entry[field]
        require_shape(isinstance(dependencies, dict), cause)
        for name, version in dependencies.items():
            if importer:
                require_shape(isinstance(version, dict) and set(version) == {"specifier", "version"}
                              and isinstance(version["specifier"], str)
                              and PNPM_REGISTRY_SPEC.fullmatch(version["specifier"]), cause)
                version = version["version"]
            # A reference is either a package/version key or a version with an
            # optional peer suffix. Require its target and registry metadata.
            # https://pnpm.io/lockfile-format
            require_shape(isinstance(name, str) and isinstance(version, str)
                          and (version in snapshots or f"{name}@{version}" in snapshots), cause)


def pnpm_boot_lock(lock, version, cause):
    # pnpm 12 records its own registry package and platform binaries in the
    # leading document. Configuration dependencies can load hooks at startup.
    # https://github.com/pnpm/pnpm/blob/v12.15.0/pnpm/docs/lockfile.md
    require_shape(set(lock) == {"lockfileVersion", "importers", "packages", "snapshots"}, cause)
    importers, packages, snapshots = pnpm_lock_entries(lock, cause)
    manager = f"pnpm@{version}"
    require_shape(importers == {".": {"configDependencies": {}, "packageManagerDependencies": {
        "pnpm": {"specifier": version, "version": version},
    }}} and manager in snapshots
        and all(name == manager or re.fullmatch(rf"@pnpm/exe\.[a-z0-9-]+@{re.escape(version)}", name)
                for name in packages)
        and not any(entry.get("requiresBuild") for entry in [*packages.values(), *snapshots.values()]), cause)


def pnpm_registry_lock(lock, manifest, cause):
    importers, packages, snapshots = pnpm_lock_entries(lock, cause)
    for entry in importers.values():
        require_shape(isinstance(entry, dict), cause)
        require_shape(not (entry.keys() - DEPENDENCY_GROUPS - {"dependenciesMeta"}), cause)
        pnpm_lock_edges(entry, snapshots, cause, importer=True)
    for field in DEPENDENCY_GROUPS & manifest.keys():
        dependencies = manifest[field]
        require_shape(isinstance(dependencies, dict)
                      and all(isinstance(spec, str) and PNPM_REGISTRY_SPEC.fullmatch(spec)
                              for spec in dependencies.values()), cause)
    # pnpm copies this field from the project manifest into its importer.
    # https://pnpm.io/lockfile-format#importers
    for entry in (manifest, *importers.values()):
        metadata = entry.get("dependenciesMeta", {})
        dependencies = set().union(*(entry[field].keys() for field in DEPENDENCY_GROUPS & entry.keys()))
        require_shape(isinstance(metadata, dict) and metadata.keys() <= dependencies
                      and all(isinstance(value, dict) and value.keys() == {"injected"}
                              and value["injected"] is False for value in metadata.values()), cause)
    require_shape(isinstance(manifest.get("scripts", {}), dict), cause)
    return [*packages.values(), *snapshots.values()]


def pnpm_script_reads(evidence, command, directory, reads, scripts, packages):
    # Installed .bin entries can shadow shell commands in package scripts.
    # Keep a reasoned claim for named tools whose command the reader cannot prove.
    bins = [(folder / "node_modules").as_posix()
            for folder in (Path(directory), *Path(directory).parents)]
    reads.update(path for path in evidence.changed if any(under(path, modules) for modules in bins))
    require_shape(not packages and not any(under(path, modules) for modules in bins for path in evidence.files),
                  "opaque-pnpm-script")
    if command[0] == "exec":
        commands = [command[1:]]
    else:
        name = command[-1]
        require_shape(name in scripts, "opaque-pnpm-script")
        events = (f"pre{name}", name, f"post{name}")
        commands = []
        for event in events:
            script = scripts.get(event, "")
            require_shape(isinstance(script, str) and "\r" not in script and "\n" not in script,
                          "opaque-pnpm-script")
            commands.append(words(script))
    visited = set()
    for args in commands:
        if args:
            evidence.shell_command(args, directory, reads, visited)


def node_reads(evidence, args, directory, reads, env_keys):
    folder = Path(directory)
    node_inputs(evidence, folder, reads)

    if npm_named_run(args):
        return
    require_shape(args == ["npm", "ci"], "opaque-shell-command")
    lock = npm_lock(evidence, folder)
    reads.add((folder / "binding.gyp").as_posix())
    require_shape("ENV" not in env_keys and not any(key.startswith("NPM_CONFIG_") for key in env_keys),
                  "opaque-node-env")
    npm_project(evidence, folder)
    require_shape(lock, "opaque-npm-lock")


def npm_project(evidence, folder):
    manifest = npm_json(evidence, (folder / "package.json").as_posix())
    require_shape(isinstance(manifest.get("scripts", {}), dict), "opaque-npm-config")
    require_shape("workspaces" not in manifest
                  and not any((parent / ".npmrc").as_posix() in evidence.files
                              for parent in (folder, *folder.parents)),
                  "opaque-npm-config")
    for parent in folder.parents:
        parent_manifest = (parent / "package.json").as_posix()
        if parent_manifest in evidence.files:
            require_shape("workspaces" not in npm_json(evidence, parent_manifest), "opaque-npm-config")
    return manifest.get("scripts", {})


def npm_json(evidence, path):
    try:
        value = json.loads(evidence.blob(path))
    except json.JSONDecodeError as error:
        raise ShapeUnreadable(f"opaque-npm-json path={path}") from error
    require_shape(isinstance(value, dict), f"opaque-npm-json path={path}")
    return value


def npm_install_reads(evidence, lock):
    # The v2/v3 lock identifies install hooks, including on a link's target.
    # https://docs.npmjs.com/cli/v11/configuring-npm/package-lock-json
    try:
        locked = npm_json(evidence, lock.as_posix())
    except ShapeUnreadable as error:
        raise Unreadable(str(error)) from error
    packages = locked.get("packages")
    require(locked.get("lockfileVersion") in (2, 3) and isinstance(packages, dict) and "" in packages,
            "opaque-npm-lock")
    require(not npm_dependency_scripts(locked), "opaque-npm-dependency")
    for name, entry in packages.items():
        if name:
            require(isinstance(entry, dict) and name.startswith("node_modules/") and not entry.get("link")
                    and isinstance(entry.get("resolved"), str) and entry["resolved"].startswith("https://"),
                    "opaque-npm-dependency")
    return packages


def derived(evidence, claimed, settings, declared, nightly, render_refusal):
    path, document, classifiers = workflow(evidence)
    jobs = document["jobs"]
    if not classifiers:
        raise SystemExit(3)
    advertised = any(publishes_lanes(jobs[name]) for name, _ in classifiers)
    if not advertised and not any(reads_lane_gate(job.get("if", "")) for job in jobs.values()):
        raise SystemExit(3)
    require("defaults" not in document, "opaque-workflow-defaults")
    workflow_env = document.get("env", {})
    workflow_words = env_words(workflow_env, "workflow")
    require(len(classifiers) == 1, "workflow-classifier-ambiguous")
    classifier, step = classifiers[0]
    lane_by_job, needs_by_job = roster(jobs, classifier, step)
    # A declared lane that gates no job, such as one a step condition reads,
    # runs where its reasoned claims name a changed path.
    ungated = sorted(set(declared) - set(lane_by_job.values()))
    lanes = {*lane_by_job.values(), *ungated}

    def keep_prerequisites(outcomes):
        # A shared lane runs its entire group. Keep each running job's gated
        # ancestors, including dependencies through jobs without gates.
        selected = {name for name, lane in lane_by_job.items() if outcomes[lane] != "miss"}
        selected.update(name for name in jobs if name not in lane_by_job
                        and jobs[name].get("if", "") not in {"always()", "${{ always() }}"})
        visited = set()
        while selected:
            name = selected.pop()
            if name in visited:
                continue
            visited.add(name)
            for dependency in needs_by_job[name]:
                if dependency in lane_by_job:
                    outcomes[lane_by_job[dependency]] = "prerequisite"
                    selected.update(job for job, lane in lane_by_job.items()
                                    if lane == lane_by_job[dependency])
                selected.add(dependency)
        return outcomes

    require(evidence.authority == evidence.compared, "comparison-base-differs")
    require(evidence.changed, "no-changed-paths")
    authority = {path, ".github/ci-lanes.conf", "Cargo.toml", "Cargo.lock",
                 *JS_CONFIG, *JS_PACKAGES, *settings}
    if not evidence.rendered:
        authority.update({".kendex-lock.json", ".kendex-generated.json"})
    for control_step in jobs[classifier]["steps"]:
        uses = control_step.get("uses", "")
        if uses.startswith("./"):
            authority.update(name for name in evidence.changed if under(name, uses[2:]))
        for installed in re.findall(r"(?:classifier/)?(\.agents/[A-Za-z0-9_./+-]+)",
                                    control_step.get("run", "")):
            authority.add(installed)
            owner = evidence.owner(installed)
            if owner:
                authority.update(name for name in evidence.changed if evidence.owner(name) == owner)
    retain_all = dict.fromkeys(lanes, "unread")
    # Checkout attributes can change the bytes of a lane input without
    # changing its blob. Both ends of a removed or moved file are in the diff.
    if evidence.changed & authority or any(Path(name).name == ".gitattributes"
                                          for name in evidence.changed):
        return keep_prerequisites(retain_all)
    fresh_variables = fresh_runner_vars(evidence, settings)

    owners = {name: {evidence.owner(name)} for name in evidence.changed if evidence.package_path(name)}
    unresolved_owners = {name for name, packages in owners.items() if None in packages}
    if unresolved_owners:
        if unresolved_owners & evidence.files.keys():
            ownership_read = evidence.base_ownership_read
            if isinstance(ownership_read, Unreadable):
                print(f"lane-reach: cause={str(ownership_read).splitlines()[0]}", file=sys.stderr)
        return keep_prerequisites(retain_all)
    if evidence.rendered:
        for name, packages in owners.items():
            if name in evidence.proved_head_ownership:
                packages.add(evidence.proved_head_ownership[name])

    def job_reach(name, lane):
        ordinary, readers = set(), []
        job = jobs[name]
        try:
            covered = job_reads(evidence, job, workflow_env, workflow_words, ordinary, readers, fresh_variables)
            unresolved = set().union(*(evidence.changed - paths for paths in covered))
        except UNAVAILABLE as error:
            cause = str(error).splitlines()
            diagnostic = f"lane-reach: job={name} cause={cause[0] if cause else type(error).__name__}"
            if not isinstance(error, NamedUnreadable):
                diagnostic += "".join(f" command={command}" for command in literal_job_dispatches(jobs[name]))
            print(diagnostic, file=sys.stderr)
            if not is_shape(error):
                return set(), evidence.changed
            # The lane's reasoned claims name what the reader misses in this
            # shape, and the reads proved before the refusal still reach the
            # job. A lane with no claim could read any changed path.
            unresolved = set() if lane in declared else evidence.changed
        reads = ordinary.union(*readers)
        packages = {evidence.owner(path) for path in reads} - {None}
        hits = (reads & evidence.changed) | {
            rendered_path for rendered_path, package_owners in owners.items()
            if packages & package_owners
        }
        return hits, unresolved

    # A changed path that several lanes read or claim reaches each of them
    # through its own hits, so it runs those lanes and no other. A path a
    # lane's reader could not rule out, where another lane reaches it too,
    # keeps every lane.
    reached = defaultdict(set)
    unread = set()
    outcomes = dict.fromkeys(lanes, "miss")
    for name, lane in [*lane_by_job.items(), *((None, lane) for lane in ungated)]:
        hits, unresolved = job_reach(name, lane) if name is not None else (set(), set())
        # A reasoned claim adds the changed paths it names to what the job reads.
        hits |= claimed.get(lane, set())
        for path in hits | unresolved:
            reached[path].add(lane)
        unread |= unresolved
        if unresolved:
            outcomes[lane] = "unread"
        elif hits and outcomes[lane] == "miss":
            outcomes[lane] = "hit"
    shared_unread = any(len(reached[path]) > 1 for path in unread)
    if shared_unread:
        return keep_prerequisites(retain_all)
    if render_refusal:
        for lane in lanes - nightly:
            if outcomes[lane] == "miss":
                outcomes[lane] = render_refusal
    return keep_prerequisites(outcomes)


def trusted_push(authority, head):
    # The runner's push payload binds the default branch and both endpoints.
    # A feature-branch parent must never become an executable graph input.
    try:
        event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
        branch = event["repository"]["default_branch"]
        return bool(branch and event["ref"] == "refs/heads/" + branch and
                    os.environ["GITHUB_REF"] == event["ref"] and event["forced"] is False and
                    event["before"] == authority and event["after"] == head)
    except UNAVAILABLE:
        return False


def main():
    repo, authority, compared, head, work, trusted, rendered, settings, event, render_refusal = sys.argv[1:]
    if event == "push" and not trusted_push(authority, head):
        return 3
    try:
        evidence = Evidence(repo, authority, compared, head, work, trusted, rendered == "render", event)
        claimed = claimed_paths(Path(work))
        declared, nightly = declared_lanes(Path(work))
        outcomes = derived(evidence, claimed, settings.split(), declared, nightly, render_refusal)
        for name, result in sorted(outcomes.items()):
            print(f"{name}\t{result}")
    except (*UNAVAILABLE, ImportError) as error:
        cause = str(error).splitlines()
        print(f"lane-reach: cause={cause[0] if cause else type(error).__name__}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
