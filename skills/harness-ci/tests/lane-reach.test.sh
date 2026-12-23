#!/usr/bin/env bash
# Inputs: harness-ci scripts, change-scope and the change-class action,
# skills/commit-guards/scripts/install-gitleaks.
set -euo pipefail
# The action and CLI spawn python3. Scope their venv to this suite's process tree.
if [ -n "${LANE_REACH_PYTHON_BIN:-}" ]; then
  export PATH="$LANE_REACH_PYTHON_BIN:$PATH"
fi
# shellcheck source=../../change-scope/tests/lib/sandbox.sh
. "$(dirname "${BASH_SOURCE[0]}")/../../change-scope/tests/lib/sandbox.sh"

root="$(cd "$TEST_DIR/../../.." && pwd)"
repo="$(new_repo lane-reach)"
trusted="$SANDBOX/base"
classifier="${ACTION_ROOT:-$root}"
action="$root/.github/actions/change-class/classify"
python3 -c 'import tomllib, yaml'

mkdir -p "$repo/.github/workflows" "$repo/tools/other" "$repo/web" "$repo/cargo" \
  "$repo/.agents/skills/math/scripts" "$repo/.codex/skills/math" "$SANDBOX/bin"
write_workflow() {
  local shape="$1" id cwd run lane needs lanes='shell cargo web installed'
  case "$shape" in
    web-site-*) lanes='guards lint-typecheck test build' ;;
  esac
  cat <<'YAML'
name: CI
on: [pull_request, merge_group, push]
YAML
  if [ "$shape" = web-site-setup-env ]; then
    printf '%s\n' 'env:' '  PNPM_VERSION: 11.28.5' '  NODE_VERSION: 24.19.0'
  fi
  cat <<'YAML'
jobs:
  changes:
    outputs:
      lanes: ${{ steps.classify.outputs.lanes }}
YAML
  if [ "$shape" = web-site-render-gate ]; then
    printf '%s\n' '      change_class: ${{ steps.classify.outputs.change_class }}' \
      '      lanes_cause: ${{ steps.classify.outputs.lanes_cause }}'
  fi
  for lane in $lanes; do
    [ "$shape:$lane" != web-site-render-gate:guards ] || continue
    printf '      lane_%s: ${{ steps.lanes.outputs.lane_%s }}\n' "$lane" "$lane"
  done
  cat <<'YAML'
    steps:
      - id: classify
        uses: vanillagreencom/kendex/.github/actions/change-class@main
      - id: lanes
        env:
          LANE_VERDICTS: ${{ steps.classify.outputs.lane_verdicts }}
        run: printf '%s\n' "$LANE_VERDICTS" >>"$GITHUB_OUTPUT"
YAML
  case "$shape" in
    web-site-*) write_site_jobs "$shape" "$lanes"; return ;;
  esac
  while IFS='|' read -r id cwd run; do
    case "$shape" in
      no-cargo|queue-prerequisite|deleted-workdir) [ "$id" != cargo ] || continue ;;
      web-only) [ "$id" = web ] || continue ;;
    esac
    lane="$id"
    needs=changes
    case "$id" in
      shell_share) lane=shell ;;
      installed) needs='[changes, shell]' ;;
    esac
    if [ "$shape:$id" = deleted-workdir:shell ]; then
      cwd=check-cwd run=true
    fi
    cat <<YAML
  $id:
    needs: $needs
    if: \${{ !cancelled() && (needs.changes.result != 'success' || (needs.changes.outputs.lanes != 'false' && needs.changes.outputs.lane_$lane != 'false')) }}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - working-directory: $cwd
        run: $run
YAML
    if [ "$id" = shell ]; then
      cat <<'YAML'
      - run: bash ./tools/shared.sh
      - working-directory: tools/other
        run: bash ../shared.sh
YAML
    fi
    if [ "$shape:$id" = queue-prerequisite:installed ]; then
      printf '%s\n' '      - run: cat ./shared.mjs'
    fi
  done <<'ROWS'
shell|.|bash ./tools/check.sh
shell_share|.|bash ./tools/peer.sh
cargo|cargo|cargo test -p primary
web|web|./node_modules/.bin/vitest run
installed|.|bash ./.agents/skills/math/scripts/check.sh
ROWS
  cat <<'YAML'
  docs:
    needs: changes
    if: ${{ !cancelled() }}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - run: test -f ./README.md
YAML
}

write_site_jobs() {
  local shape="$1" lanes="$2" lane script runner condition pnpm_version node_version
  pnpm_version=11.28.5 node_version=24.19.0
  if [ "$shape" = web-site-setup-env ]; then
    pnpm_version='${{ env.PNPM_VERSION }}' node_version='${{ env.NODE_VERSION }}'
  fi
  for lane in $lanes; do
    runner=ubuntu-latest
    condition="\${{ !cancelled() && (needs.changes.result != 'success' || (needs.changes.outputs.lanes != 'false' && needs.changes.outputs.lane_$lane != 'false')) }}"
    case "$shape:$lane" in
      web-site-upstream:*|web-site-setup-env:lint-typecheck)
        runner="\${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}" ;;
      web-site-render-gate:guards)
        condition="\${{ !cancelled() && (needs.changes.result != 'success' || needs.changes.outputs.change_class != 'render' || needs.changes.outputs.lanes != 'false' || needs.changes.outputs.lanes_cause != 'render') }}" ;;
    esac
    cat <<YAML
  $lane:
    needs: changes
    if: $condition
    runs-on: $runner
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
        with:
          ref: \${{ github.sha }}
          persist-credentials: false
YAML
    if [ "$lane" = guards ]; then
      if [ "$shape" = web-site-upstream ]; then
        cat <<'YAML'
      - run: .agents/skills/commit-guards/scripts/commit-guards all --base origin/main --skip-unscoped
      - run: .agents/skills/doc-limits/scripts/doc-limits
      - uses: actions/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1
        with:
          node-version: 24.19.0
      - run: node scripts/check-content-pages.mjs
      - env:
          GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}
          DEFAULT_BRANCH: ${{ github.event.repository.default_branch }}
          REPOSITORY: ${{ github.repository }}
        run: gh repo clone "$REPOSITORY" "$RUNNER_TEMP/bot-policy" -- --depth 1 --single-branch --branch "$DEFAULT_BRANCH"
      - env:
          PACKAGE: .agents/skills/github-repository-settings
        run: |
          if diff -r "$RUNNER_TEMP/bot-policy/$PACKAGE" "$PACKAGE" > /dev/null; then
            checker="$RUNNER_TEMP/bot-policy/$PACKAGE"
          else
            echo "::warning::$PACKAGE differs from the default branch"
            checker="$PACKAGE"
          fi
          "$checker/scripts/bot-instructions" check --repo "$GITHUB_WORKSPACE" --spec "$GITHUB_WORKSPACE/$PACKAGE"
YAML
      else
        printf '%s\n' '      - run: cat ./src/content/pages.ts'
      fi
      continue
    fi
    script="$lane"
    [ "$lane" != lint-typecheck ] || script=lint
    cat <<YAML
      - uses: pnpm/action-setup@73e46992e05b19abd31f2f3c20e0e7370d762115
        with:
          version: $pnpm_version
      - uses: actions/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1
        with:
          node-version: $node_version
          cache: pnpm
      - run: pnpm install --frozen-lockfile
      - run: pnpm run $script
YAML
  done
}
write_workflow full >"$repo/.github/workflows/ci.yml"

printf '%s\n' 'cat ./tools/outer.sh' 'source ./tools/outer.sh' 'cat ./shared.mjs' >"$repo/tools/check.sh"
printf '%s\n' 'source ./tools/input.sh' >"$repo/tools/outer.sh"
printf '%s\n' 'true' >"$repo/tools/input.sh"
printf '%s\n' 'true' >"$repo/tools/peer.sh"
printf '%s\n' 'source ./context.sh' >"$repo/tools/shared.sh"
printf '%s\n' 'true' >"$repo/context.sh"
printf '%s\n' 'true' >"$repo/tools/other/context.sh"
printf '%s\n' 'Fixture documentation' >"$repo/README.md"
printf '%s\n' 'true' >"$repo/.agents/skills/math/scripts/check.sh"
printf '%s\n' 'installed' >"$repo/.codex/skills/math/SKILL.md"
reader=.agents/skills/harness-ci/scripts/change-class
mkdir -p "$repo/${reader%/*}"
printf '%s\n' '# HARNESS_CI_PER_PUSH_REASON is read by this render.' >"$repo/$reader"
cat >"$repo/.kendex-generated.json" <<'JSON'
[".agents/skills/math/scripts/check.sh",".codex/skills/math/SKILL.md"]
JSON
cat >"$repo/.kendex-lock.json" <<'JSON'
{"entries":{
  "skill:math:claude":{"enabled":true,"sourceRepo":"example/catalog","emitted":{"kind":"skill","name":"math","paths":[".agents/skills/math"]}},
  "skill:math:codex":{"enabled":true,"sourceRepo":"example/catalog","emitted":{"kind":"skill","name":"math","paths":[".agents/skills/math",".codex/skills/math"]}},
  "mcp:native:copilot":{"enabled":true,"sourceRepo":"example/catalog"}
}}
JSON

cat >"$repo/cargo/Cargo.toml" <<'TOML'
[workspace]
resolver = "2"
members = ["primary", "bridge", "leaf", "spare"]
TOML
for package in primary bridge leaf spare; do
  mkdir -p "$repo/cargo/$package/src"
  cat >"$repo/cargo/$package/Cargo.toml" <<TOML
[package]
name = "$package"
version = "0.1.0"
edition = "2021"
TOML
  printf 'pub fn value() -> u8 { 42 }\n' >"$repo/cargo/$package/src/lib.rs"
done
printf '\n[dependencies]\nbridge = { path = "../bridge" }\n' >>"$repo/cargo/primary/Cargo.toml"
printf '\n[dependencies]\nleaf = { path = "../leaf" }\n' >>"$repo/cargo/bridge/Cargo.toml"
(cd "$repo/cargo" && cargo generate-lockfile --offline)

printf '%s\n' '{"type":"module","devDependencies":{"vitest":"4.1.11"}}' >"$repo/web/package.json"
printf '%s\n' 'export { value } from "./café.mjs"' >"$repo/web/bridge.mjs"
printf '%s\n' 'export const value = 42' >"$repo/web/café.mjs"
printf '%s\n' 'export const spare = 42' >"$repo/web/spare-é.mjs"
printf '%s\n' 'export const shared = 42' >"$repo/shared.mjs"
cat >"$repo/web/check.test.mjs" <<'JS'
import { expect, test } from 'vitest'
import { value } from './bridge.mjs'
import { shared } from '../shared.mjs'
test('module', () => expect(value + shared).toBe(84))
JS
printf '%s\n' 'shell external.settings # reason: the external runner reads the setting' \
  >"$repo/.github/ci-lanes.conf"
printf 'node_modules\n' >"$repo/.gitignore"

git -C "$repo" add -A
git -C "$repo" commit -qm 'queue default'
queue_base="$(git -C "$repo" rev-parse HEAD)"
printf '[env]\nHARNESS_CI_PER_PUSH_REASON = "direct render landings"\n' >"$repo/kendex.settings.toml"
git -C "$repo" add -A
git -C "$repo" commit -qm 'per-push opt-back'
opted_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-static "$opted_base"
write_workflow no-cargo >"$repo/.github/workflows/ci.yml"
git -C "$repo" commit -qam 'static shell, Vitest and installed-package lanes'
static_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-vitest-package "$static_base"
write_workflow web-only >"$repo/.github/workflows/ci.yml"
git -C "$repo" rm -q -- .github/ci-lanes.conf
printf '%s\n' 'export const value = 42' >"$repo/.codex/skills/math/imported.mjs"
printf '%s\n' 'export const sibling = 42' >"$repo/.codex/skills/math/sibling.mjs"
cat >"$repo/.kendex-generated.json" <<'JSON'
[".agents/skills/math/scripts/check.sh",".codex/skills/math/SKILL.md",".codex/skills/math/imported.mjs",".codex/skills/math/sibling.mjs"]
JSON
cat >"$repo/web/check.test.mjs" <<'JS'
import { expect, test } from 'vitest'
import { value } from '../.codex/skills/math/imported.mjs'
test('installed package', () => expect(value).toBe(42))
JS
git -C "$repo" add -A
git -C "$repo" commit -qm 'Vitest reads a module from an installed package'
vitest_package_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-vitest-copilot "$vitest_package_base"
mkdir -p "$repo/.github/skills"
git -C "$repo" mv -- .codex/skills/math .github/skills/math
python3 - "$repo" <<'PY'
from pathlib import Path
import sys
root = Path(sys.argv[1])
for name in ('.kendex-generated.json', '.kendex-lock.json', 'web/check.test.mjs'):
    path = root / name
    source = path.read_text()
    updated = source.replace('.codex/skills', '.github/skills').replace(
        'skill:math:codex', 'skill:math:copilot')
    assert updated != source
    path.write_text(updated)
PY
git -C "$repo" commit -qam 'Vitest reads a module from a Copilot copy-mode skill'
vitest_copilot_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-vitest-disabled "$vitest_copilot_base"
git -C "$repo" mv -- .github/skills/math/SKILL.md .github/skills/math/SKILL.md.disabled
python3 - "$repo" <<'PY'
import json
from pathlib import Path
import sys
root = Path(sys.argv[1])
inventory = root / '.kendex-generated.json'
paths = json.loads(inventory.read_text())
paths[paths.index('.github/skills/math/SKILL.md')] += '.disabled'
inventory.write_text(json.dumps(paths) + '\n')
lock = root / '.kendex-lock.json'
record = json.loads(lock.read_text())
record['entries']['skill:math:copilot']['enabled'] = False
lock.write_text(json.dumps(record) + '\n')
PY
git -C "$repo" commit -qam 'the Copilot copy of the skill is switched off'
vitest_disabled_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-vitest-unowned "$vitest_disabled_base"
printf '%s\n' '{"entries":[]}' >"$repo/.kendex-lock.json"
git -C "$repo" commit -qam 'an install record the reader cannot use'
vitest_unowned_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-agent-pair "$static_base"
mkdir -p "$repo/.codex/agents" "$repo/.github/agents"
printf 'name = "auditor"\n' >"$repo/.codex/agents/auditor.toml"
printf 'auditor\n' >"$repo/.github/agents/auditor.agent.md"
printf '%s\n' 'cat ./.github/agents/auditor.agent.md' >"$repo/tools/check.sh"
python3 - "$repo" <<'PY'
import json
from pathlib import Path
import sys
root = Path(sys.argv[1])
renders = {'codex': '.codex/agents/auditor.toml', 'copilot': '.github/agents/auditor.agent.md'}
inventory = root / '.kendex-generated.json'
inventory.write_text(json.dumps(json.loads(inventory.read_text()) + list(renders.values())) + '\n')
lock = root / '.kendex-lock.json'
record = json.loads(lock.read_text())
for harness, path in renders.items():
    record['entries'][f'agent:auditor:{harness}'] = {
        'enabled': True, 'sourceRepo': 'example/catalog',
        'emitted': {'kind': 'agent', 'name': 'auditor', 'paths': [path]},
    }
lock.write_text(json.dumps(record) + '\n')
PY
git -C "$repo" add -A
git -C "$repo" commit -qm 'a shell lane reads the Copilot render of an agent package'
agent_pair_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-command-pair "$static_base"
mkdir -p "$repo/.claude/commands" "$repo/.agents/skills/audit"
printf 'audit\n' >"$repo/.claude/commands/audit.md.disabled"
printf 'audit\n' >"$repo/.agents/skills/audit/SKILL.md.disabled"
printf '%s\n' 'cat ./.agents/skills/audit/SKILL.md.disabled' >"$repo/tools/check.sh"
python3 - "$repo" <<'PY'
import json
from pathlib import Path
import sys
root = Path(sys.argv[1])
# kendex emits a Codex command as a skill tree and parks both renders.
renders = {
    'claude': ('command', '.claude/commands/audit.md.disabled', '.claude/commands/audit.md.disabled'),
    'codex': ('skill', '.agents/skills/audit/SKILL.md.disabled', '.agents/skills/audit'),
}
inventory = root / '.kendex-generated.json'
inventory.write_text(json.dumps(json.loads(inventory.read_text()) +
                                [path for _, path, _ in renders.values()]) + '\n')
lock = root / '.kendex-lock.json'
record = json.loads(lock.read_text())
for harness, (kind, _, position) in renders.items():
    record['entries'][f'command:audit:{harness}'] = {
        'enabled': False, 'sourceRepo': 'example/catalog',
        'emitted': {'kind': kind, 'name': 'audit', 'paths': [position]},
    }
lock.write_text(json.dumps(record) + '\n')
PY
git -C "$repo" add -A
git -C "$repo" commit -qm 'a shell lane reads the Codex render of a switched-off command'
command_pair_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-deleted-workdir "$static_base"
write_workflow deleted-workdir >"$repo/.github/workflows/ci.yml"
mkdir -p "$repo/check-cwd"
printf 'only\n' >"$repo/check-cwd/only.txt"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a check working directory with one tracked file'
deleted_workdir_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-symlink "$static_base"
mkdir -p "$repo/other/subdir"
ln -s other/subdir "$repo/link"
: >"$repo/other/subdir/.gitkeep"
printf 'old\n' >"$repo/other/input.txt"
printf 'root\n' >"$repo/input.txt"
printf 'cat ./link/../input.txt\n' >"$repo/tools/check.sh"
# The link refuses the shell job; a claim would select the lane in its place.
git -C "$repo" rm -q -- .github/ci-lanes.conf
git -C "$repo" add -A
git -C "$repo" commit -qm 'shell input through a symlink and parent component'
symlink_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-parent-hop "$static_base"
mkdir -p "$repo/tools/cache"
printf 'only\n' >"$repo/tools/cache/only.txt"
printf 'input\n' >"$repo/tools/input.txt"
printf 'cat ./tools/cache/../input.txt\n' >"$repo/tools/check.sh"
git -C "$repo" add -A
git -C "$repo" commit -qm 'shell input through a tracked directory and a parent component'
parent_hop_base="$(git -C "$repo" rev-parse HEAD)"
edit_file() { # FILE OLD NEW...: replace the first OLD of each pair, which must be present
  python3 - "$@" <<'PY'
from pathlib import Path
import sys
path, *pairs = sys.argv[1:]
path = Path(path)
source = path.read_text()
for old, new in zip(pairs[::2], pairs[1::2]):
    old, new = old.replace("\\n", "\n"), new.replace("\\n", "\n")
    assert old in source, old
    source = source.replace(old, new, 1)
path.write_text(source)
PY
}
edit_workflow() { edit_file "$repo/.github/workflows/ci.yml" "$@"; }
git -C "$repo" checkout -qb fixture-workflow-env "$static_base"
# A consumer ci.yml shape: literal workflow env that every job inherits.
edit_workflow '\njobs:\n' \
  '\nenv:\n  CARGO_TERM_COLOR: always\n  RUSTFLAGS: -D warnings\n  CI_CONFIG: ci/settings.toml\n  BASH_ENV: ./tools/env.sh\njobs:\n'
printf 'source ./tools/env-lib.sh\n' >"$repo/tools/env.sh"
# Only BASH_ENV is sourced: this file is no shell the reader can follow.
mkdir -p "$repo/ci"
printf '[ci]\nmode = "strict"\n' >"$repo/ci/settings.toml"
printf 'true\n' >"$repo/tools/env-lib.sh"
printf 'setting\n' >"$repo/orphan.settings"
printf '%s\n' 'orphan orphan.settings # reason: a job in another workflow reads the setting' \
  >>"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a literal workflow env and a declared lane that gates no job'
workflow_env_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-workflow-env-step "$workflow_env_base"
edit_workflow '      - run: test -f ./README.md\n' \
  "      - run: test -f ./README.md\n      - if: needs.changes.outputs.lane_orphan != 'false'\n        run: cat ./orphan.settings\n"
git -C "$repo" commit -qam 'a step in an ungated job reads the ungated lane'
git -C "$repo" checkout -qb fixture-workflow-env-unreadable "$workflow_env_base"
# The dispatch would otherwise name the job's own command in the diagnostic.
edit_workflow '        run: bash ./tools/check.sh\n' \
  '        run: bash ./tools/check.sh\n      - run: bin/check --lane shell\n'
printf 'export PATH="$PWD/bin:$PATH"\n' >"$repo/tools/env.sh"
git -C "$repo" commit -qam 'a BASH_ENV script the shell reader cannot follow'
# Each workflow shape the reader refuses, as branch fixture-LABEL.
while IFS='|' read -r refusal old new; do
  git -C "$repo" checkout -qb "fixture-$refusal" "$workflow_env_base"
  edit_workflow "$old" "$new"
  git -C "$repo" commit -qam "$refusal"
done <<'ROWS'
workflow-env-expression|  RUSTFLAGS: -D warnings\n|  RUSTFLAGS: ${{ vars.RUSTFLAGS }}\n
workflow-env-absolute|  CI_CONFIG: ci/settings.toml\n|  CI_CONFIG: /home/runner/work/R/R/ci/settings.toml\n
workflow-env-bash-env-absolute|  BASH_ENV: ./tools/env.sh\n|  BASH_ENV: /home/runner/work/R/R/tools/env.sh\n
workflow-env-bash-env-blank|  BASH_ENV: ./tools/env.sh\n|  BASH_ENV: ./tools/env ci.sh\n
workflow-env-option|  RUSTFLAGS: -D warnings\n|  RUSTFLAGS: -C link-arg=-Tlink.x\n
workflow-defaults|\nenv:\n|\ndefaults:\n  run:\n    working-directory: tools\nenv:\n
ROWS
# An env value naming a file a tool loads as code, which reads a sibling.
git -C "$repo" checkout -qb fixture-workflow-env-preload "$workflow_env_base"
edit_workflow '  CI_CONFIG: ci/settings.toml\n' \
  '  CI_CONFIG: ci/settings.toml\n  NODE_OPTIONS: --require ./tools/setup.cjs\n'
printf "require('./setup-lib.cjs')\n" >"$repo/tools/setup.cjs"
printf 'module.exports = 42\n' >"$repo/tools/setup-lib.cjs"
# A claim names another input, so no unclaimed lane keeps the shell lane as its prerequisite.
printf '%s\n' 'installed installed.settings # reason: the installed check reads the setting' \
  >>"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a workflow env preload requires a sibling module'
git -C "$repo" checkout -qb fixture-workflow-env-wrapper "$workflow_env_base"
edit_workflow '  CI_CONFIG: ci/settings.toml\n' '  CI_CONFIG: ci/settings.toml\n  RUSTC_WRAPPER: ./tools/wrap.sh\n'
printf '#!/usr/bin/env bash\nsource ./tools/wrap-lib.sh\n' >"$repo/tools/wrap.sh"
chmod +x "$repo/tools/wrap.sh"
printf 'true\n' >"$repo/tools/wrap-lib.sh"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a workflow env wrapper sources a helper'
# Talk's app job at talk a0ba803ae, with its root package files and scripts.
# Read every pnpm command before a shape refusal can fall back to the claim.
git -C "$repo" checkout -qb fixture-pnpm "$static_base"
write_workflow web-only >"$repo/.github/workflows/ci.yml"
edit_workflow '      - uses: actions/checkout@v7\n      - working-directory: web\n        run: ./node_modules/.bin/vitest run\n' \
  '      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n        with:\n          persist-credentials: false\n      - uses: actions/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1 # v7.1.0\n        with:\n          node-version-file: .nvmrc\n      - uses: pnpm/action-setup@73e46992e05b19abd31f2f3c20e0e7370d762115 # v6.1.1\n      - run: pnpm install --frozen-lockfile\n      - run: pnpm lint\n      - run: pnpm typecheck\n      - run: pnpm test\n'
printf '%s\n' '{"private":true,"packageManager":"pnpm@12.3.4","scripts":{"lint":"eslint .","typecheck":"tsc --noEmit","test":"jest"},"devDependencies":{"eslint":"^9.0.0","jest":"^30.0.0","typescript":"^5.9.0"}}' >"$repo/package.json"
printf 'allowBuilds:\n  esbuild: true\noverrides:\n  semver: ^7.6.0\n' >"$repo/pnpm-workspace.yaml"
printf "lockfileVersion: '9.0'\n" >"$repo/pnpm-lock.yaml"
printf '24\n' >"$repo/.nvmrc"
printf 'export default []\n' >"$repo/eslint.config.js"
printf '{}\n' >"$repo/tsconfig.json"
mkdir -p "$repo/src"
printf 'export const app = 42\n' >"$repo/src/app.ts"
printf '%s\n' 'web src/* eslint.config.js # reason: eslint, tsc and jest read the sources' >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm "Talk's pnpm app job"
pnpm_base="$(git -C "$repo" rev-parse HEAD)"
while IFS= read -r command; do
  variant="${command%%:*}"
  git -C "$repo" checkout -qb "fixture-pnpm-command-$variant" "$pnpm_base"
  edit_workflow 'runs-on: ubuntu-latest' 'runs-on: self-hosted'
  edit_workflow '      - run: pnpm install --frozen-lockfile\n      - run: pnpm lint\n      - run: pnpm typecheck\n      - run: pnpm test\n' \
    "      - run: ${command#*:}\n"
  git -C "$repo" add .github/workflows/ci.yml
  git -C "$repo" commit -qm "package manager at a shell command position: $variant"
done <<'COMMANDS'
cd:cd . && pnpm install
or:false||pnpm install
semicolon:true; pnpm install
pipe:true | pnpm install
environment:CI=true pnpm install
computed:cd . && BUILD_REV=$(git rev-parse HEAD) pnpm install
computed-npm:cd . && BUILD_REV=$(git rev-parse HEAD) npm ci
npm:cd . && npm ci
argument:echo '&&' pnpm install
COMMANDS
# A package runs its test from inside the workspace under a source-only claim.
git -C "$repo" checkout -qb fixture-pnpm-ancestor "$pnpm_base"
edit_workflow '      - run: pnpm install --frozen-lockfile\n      - run: pnpm lint\n      - run: pnpm typecheck\n      - run: pnpm test\n' \
  '      - working-directory: app\n        run: pnpm test\n'
mkdir -p "$repo/app"
printf '%s\n' '{"private":true,"scripts":{"test":"node ../src/app.ts"}}' >"$repo/app/package.json"
printf 'packages:\n  - app\n' >>"$repo/pnpm-workspace.yaml"
printf 'registry=https://registry.npmjs.org/\n' >"$repo/.npmrc"
printf 'module.exports = { hooks: {} }\n' >"$repo/.pnpmfile.cjs"
printf '%s\n' 'web src/* # reason: the app test runs the sources' >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'pnpm test in a workspace package'
pnpm_ancestor_base="$(git -C "$repo" rev-parse HEAD)"
# The same setup steps with a shell step in place of its pnpm steps, and no claim.
git -C "$repo" checkout -qb fixture-pnpm-setup "$pnpm_base"
edit_workflow '      - run: pnpm install --frozen-lockfile\n      - run: pnpm lint\n      - run: pnpm typecheck\n      - run: pnpm test\n' \
  '      - run: bash ./tools/test.sh\n'
printf 'true\n' >"$repo/tools/test.sh"
git -C "$repo" rm -q -- .github/ci-lanes.conf
git -C "$repo" add -A
git -C "$repo" commit -qm 'setup actions and a shell step'
pnpm_setup_base="$(git -C "$repo" rev-parse HEAD)"
# kendex-web f459d22 supplies these job steps and the setup pins. The fixture
# maps guards to a lane and substitutes the literal values of the version env
# inputs. The positive case uses a literal runner and scripts with fixed reads.
git -C "$repo" checkout -qb fixture-web-site-proved "$pnpm_setup_base"
write_workflow web-site-proved >"$repo/.github/workflows/ci.yml"
mkdir -p "$repo/src/content/docs"
printf 'export const pages = []\n' >"$repo/src/content/pages.ts"
printf 'export const other = 42\n' >"$repo/src/other.ts"
printf 'export const test = 42\n' >"$repo/src/test.ts"
printf '# Overview\n' >"$repo/src/content/docs/overview.md"
printf 'HARNESS_CI_DOCS_PATHS = "src/content/docs/overview.md"\n' >>"$repo/kendex.settings.toml"
printf '%s\n' '{"scripts":{"lint":"cat ./src/other.ts","test":"cat ./src/test.ts","build":"cat ./src/content/docs/overview.md"}}' \
  >"$repo/package.json"
printf 'packages: []\n' >"$repo/pnpm-workspace.yaml"
printf "lockfileVersion: '9.0'\nimporters:\n  .: {}\n" >"$repo/pnpm-lock.yaml"
git -C "$repo" add -A
git -C "$repo" commit -qm 'script-free pnpm jobs shaped like kendex-web'

git -C "$repo" checkout -qb fixture-web-site-render-gate fixture-web-site-proved
write_workflow web-site-render-gate >"$repo/.github/workflows/ci.yml"
mkdir -p "$repo/src/app"
printf 'export const app = 42\n' >"$repo/src/app/layout.tsx"
printf '%s\n' '{"scripts":{"lint":"cat ./src/app/layout.tsx","test":"cat ./src/app/layout.tsx","build":"cat ./src/app/layout.tsx"}}' \
  >"$repo/package.json"
cat >"$repo/.github/ci-lanes.conf" <<'CLAIMS'
guards src/content/docs/* # reason: the guards job checks product documentation
lint-typecheck src/app/* # reason: lint reads application source
test src/app/* # reason: tests exercise application source
build src/app/* # reason: the build bundles application source
CLAIMS
git -C "$repo" add -A
git -C "$repo" commit -qm 'kendex-web render-only guards and reasoned product lanes'

git -C "$repo" checkout -qb fixture-web-site-setup-undeclared fixture-web-site-proved
write_workflow web-site-setup-env >"$repo/.github/workflows/ci.yml"
git -C "$repo" add .github/workflows/ci.yml
git -C "$repo" commit -qm 'kendex-web version inputs and an undeclared runner variable'
git -C "$repo" checkout -qb fixture-web-site-setup-env
printf 'HARNESS_CI_FRESH_RUNNER_VARS = "CI_RUNNER_2V"\n' >>"$repo/kendex.settings.toml"
git -C "$repo" add kendex.settings.toml
git -C "$repo" commit -qm 'declare the runner variable fresh on the base'
while IFS='~' read -r variant declaration; do
  git -C "$repo" checkout -qb "fixture-web-site-setup-$variant" fixture-web-site-setup-undeclared
  printf '%s\n' "$declaration" >>"$repo/kendex.settings.toml"
  git -C "$repo" commit -qam "runner attestation is unanswered for $variant"
done <<'ATTESTATION'
quoted-runner~"HARNESS_CI_FRESH_RUNNER_VARS" = "CI_RUNNER_2V"
unrelated-runner~HARNESS_CI_FRESH_RUNNER_VARS = "CI_RUNNER_4V"
ATTESTATION
while IFS='~' read -r variant old new; do
  git -C "$repo" checkout -qb "fixture-web-site-setup-$variant" fixture-web-site-setup-env
  edit_workflow "$old" "$new"
  git -C "$repo" add .github/workflows/ci.yml
  git -C "$repo" commit -qm "refuse $variant in setup inputs or runner"
done <<'SETUP'
unset-version~  PNPM_VERSION: 11.28.5\n~
step-env~        with:\n          node-version: ${{ env.NODE_VERSION }}~        env:\n          NODE_VERSION: 24.17.0\n        with:\n          node-version: ${{ env.NODE_VERSION }}
job-env~    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}~    env:\n      PNPM_VERSION: 11.28.4\n    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}
other-runner~    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}~    runs-on: ${{ vars.CI_RUNNER_2V }}
SETUP

git -C "$repo" checkout -qb fixture-web-site-upstream fixture-web-site-proved
write_workflow web-site-upstream >"$repo/.github/workflows/ci.yml"
printf 'HARNESS_CI_FRESH_RUNNER_VARS = "CI_RUNNER_2V"\n' >>"$repo/kendex.settings.toml"
cat >>"$repo/pnpm-workspace.yaml" <<'YAML'
allowBuilds:
  '@prisma/client': true
  better-sqlite3: true
  esbuild: true
  unrs-resolver: true
onlyBuiltDependencies:
  - '@prisma/client'
  - better-sqlite3
  - esbuild
  - unrs-resolver
YAML
git -C "$repo" add -A
git -C "$repo" commit -qm 'kendex-web configuration permits builds and has opaque guards'

write_pnpm_peer_lock() {
  if [ "$1" != peer-lock ]; then
    # pnpm 12.15.0's generated boot document with the Ubuntu x64 binary.
    cat <<'YAML'
---
lockfileVersion: '9.0'
importers:
  .:
    configDependencies: {}
    packageManagerDependencies:
      pnpm:
        specifier: 12.15.0
        version: 12.15.0
packages:
  '@pnpm/exe.linux-x64@12.15.0':
    resolution: {integrity: sha512-yc+QlZR+9+nr29J4fRzhMoapgxTBDndq/+peyoq1XUufnQFnfbXUMFudDIKzHi545linGqmOmXfn0NoufNgcOg==}
    cpu: [x64]
    os: [linux]
    libc: [glibc]
  pnpm@12.15.0:
    resolution: {integrity: sha512-s5UdbW/0qfE9x89WzSjSuOs328ycaOUuHhGRhz6p+CoBcoerULqtxczElPA2xnwOR+sTYIwvo29HcRth6hKOYQ==}
    engines: {node: '>=18'}
    hasBin: true
snapshots:
  '@pnpm/exe.linux-x64@12.15.0':
    optional: true
  pnpm@12.15.0:
    optionalDependencies:
      '@pnpm/exe.linux-x64': 12.15.0
---
YAML
  fi
  # Generated by pnpm for react and react-dom 19.1.0.
  cat <<'YAML'
lockfileVersion: '9.0'
settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false
importers:
  .:
    dependencies:
      react:
        specifier: 19.1.0
        version: 19.1.0
      react-dom:
        specifier: 19.1.0
        version: 19.1.0(react@19.1.0)
packages:
  react-dom@19.1.0:
    resolution: {integrity: sha512-Xs1hdnE+DyKgeHJeJznQmYMIBG3TKIHJJT95Q58nHLSrElKlGQqDTR2HQ9fx5CN/Gk6Vh/kupBTDLU11/nDk/g==}
    peerDependencies:
      react: ^19.1.0
  react@19.1.0:
    resolution: {integrity: sha512-FS+XFBNvn3GTAWq26joslQgWNoFu08F4kl0J4CgdNKADkdSGXQyTCnKteIAJy96Br6YbpEU1LSzV5dYtjMkMDg==}
    engines: {node: '>=0.10.0'}
  scheduler@0.26.0:
    resolution: {integrity: sha512-NlHwttCI/l5gCPR3D1nNXtWABUmBwvZpEQiD4IXSbIDq8BzLIK/7Ir5gTFSGZDUu37K5cMNp0hFtzO38sC7gWA==}
snapshots:
  react-dom@19.1.0(react@19.1.0):
    dependencies:
      react: 19.1.0
      scheduler: 0.26.0
  react@19.1.0: {}
  scheduler@0.26.0: {}
YAML
}

while IFS='|' read -r variant commands; do
  git -C "$repo" checkout -qb "fixture-pnpm-proof-$variant" fixture-web-site-proved
  write_workflow web-only >"$repo/.github/workflows/ci.yml"
  edit_workflow '      - working-directory: web\n        run: ./node_modules/.bin/vitest run\n' \
    '      - uses: pnpm/action-setup@v6.1.1\n        with:\n          version: 11.28.5\n      - run: '"$commands"'\n      - run: cat ./src/content/docs/overview.md\n'
  case "$variant" in
    invalid-pin) edit_workflow 'pnpm/action-setup@v6.1.1' 'pnpm/action-setup@main' ;;
    action-install)
      edit_workflow '      - uses: pnpm/action-setup@v6.1.1\n' \
        '      - run: true\n        continue-on-error: true\n      - uses: pnpm/action-setup@v6.1.1\n'
      edit_workflow '          version: 11.28.5\n' '          version: 11.28.5\n          run_install: true\n'
      printf 'module.exports = { hooks: {} }\n' >"$repo/.pnpmfile.cjs"
      ;;
    runner|mixed-runner*)
      edit_workflow '    runs-on: ubuntu-latest\n' '    runs-on: self-hosted\n'
      if [ "$variant" != runner ]; then
        edit_workflow '      - uses: pnpm/action-setup@v6.1.1\n' \
          '      - run: npm pkg get name\n      - uses: pnpm/action-setup@v6.1.1\n'
      fi
      case "$variant" in
        mixed-runner-opaque-prefix)
          edit_workflow '      - run: npm pkg get name\n' \
            '      - run: true\n        continue-on-error: true\n      - run: npm pkg get name\n' ;;
        mixed-runner-continued)
          edit_workflow '      - run: pnpm install --frozen-lockfile --ignore-scripts\n' \
            '      - run: |\n          pnpm install \\n            --frozen-lockfile --ignore-scripts\n' ;;
      esac
      if [ "$variant" != runner ]; then
        printf "module.exports = require('./tools/pnpm-hook.cjs')\n" >"$repo/.pnpmfile.cjs"
        printf 'module.exports = { hooks: {} }\n' >"$repo/tools/pnpm-hook.cjs"
      fi
      ;;
    manager-conflict)
      edit_workflow '          version: 11.28.5\n' '          version: 11.28.5\n          package_json_file: .github/setup.json\n'
      printf '%s\n' '{"packageManager":"pnpm@11.28.5"}' >"$repo/.github/setup.json"
      printf '%s\n' '{"packageManager":"pnpm@9.15.9"}' >"$repo/package.json"
      ;;
    dev-manager-conflict)
      printf '%s\n' '{"devEngines":{"packageManager":{"name":"pnpm","version":"9.15.9","onFail":"download"}}}' >"$repo/package.json"
      ;;
    manager-old) edit_workflow '          version: 11.28.5\n' '          version: 9.15.9\n' ;;
    manager-missing) edit_workflow '        with:\n          version: 11.28.5\n' '' ;;
    npm-ci-prefix)
      edit_workflow '      - uses: pnpm/action-setup@v6.1.1\n' \
        '      - run: npm ci\n      - uses: pnpm/action-setup@v6.1.1\n'
      edit_file "$repo/package.json" '{"scripts":' '{"devDependencies":{"semver":"7.7.2"},"scripts":'
      printf '%s\n' '{"lockfileVersion":3,"packages":{"":{"devDependencies":{"semver":"7.7.2"}},"node_modules/semver":{"version":"7.7.2","resolved":"https://registry.npmjs.org/semver/-/semver-7.7.2.tgz","bin":{"semver":"bin/semver.js"}}}}' \
        >"$repo/package-lock.json"
      printf 'verifyDepsBeforeRun: false\n' >>"$repo/pnpm-workspace.yaml"
      ;;
    importer-meta)
      printf '%s\n' '{"dependencies":{"chalk":"5.4.1"},"dependenciesMeta":{"chalk":{"injected":false}}}' >"$repo/package.json"
      # Generated by pnpm 11.28.5 for this registry dependency.
      cat >"$repo/pnpm-lock.yaml" <<'YAML'
lockfileVersion: '9.0'
settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false
importers:
  .:
    dependencies:
      chalk:
        specifier: 5.4.1
        version: 5.4.1
    dependenciesMeta:
      chalk:
        injected: false
packages:
  chalk@5.4.1:
    resolution: {integrity: sha512-zgVZuo2WcZgfUEmsn6eO3kINexW8RAE4maiQ8QNs8CtpPCSyMiYsULR3HQYkm3w8FIA3SberyMJMSldGsW+U3w==}
    engines: {node: ^12.17.0 || ^14.13 || >=16.0.0}
snapshots:
  chalk@5.4.1: {}
YAML
      ;;
    peer-lock|boot-lock|boot-config|boot-mismatch|peer-unresolved)
      write_pnpm_peer_lock "$variant" >"$repo/pnpm-lock.yaml"
      if [ "$variant" = peer-lock ]; then
        printf '%s\n' '{"dependencies":{"react":"19.1.0","react-dom":"19.1.0"}}' >"$repo/package.json"
      else
        edit_workflow '          version: 11.28.5\n' '          version: 12.15.0\n'
        printf '%s\n' '{"packageManager":"pnpm@12.15.0","dependencies":{"react":"19.1.0","react-dom":"19.1.0"}}' >"$repo/package.json"
      fi
      case "$variant" in
        boot-config)
          edit_file "$repo/pnpm-lock.yaml" '    configDependencies: {}\n' \
            '    configDependencies:\n      pnpm-hook: {specifier: 1.0.0, version: 1.0.0}\n' ;;
        boot-mismatch) edit_file "$repo/pnpm-lock.yaml" '        version: 12.15.0\n' '        version: 12.14.0\n' ;;
        peer-unresolved)
          edit_file "$repo/pnpm-lock.yaml" '        version: 19.1.0(react@19.1.0)\n' \
            '        version: 19.1.1(react@19.1.0)\n' ;;
      esac
      ;;
    hook) printf 'module.exports = { hooks: {} }\n' >"$repo/.pnpmfile.cjs" ;;
    local) printf '%s\n' '{"dependencies":{"local":"file:./tools"}}' >"$repo/package.json" ;;
    lifecycle) printf '%s\n' '{"scripts":{"pnpm:devPreinstall":"cat ./README.md"}}' >"$repo/package.json" ;;
    workspace-link)
      git -C "$repo" rm -q -- web/package.json
      printf 'allowBuilds: {}\n' >"$repo/pnpm-workspace.yaml"
      ln -s ../base "$repo/additional-project"
      [ -L "$repo/additional-project" ]
      ;;
    workspace-glob)
      git -C "$repo" rm -q -- web/package.json
      printf 'packages: ["../base"]\n' >"$repo/pnpm-workspace.yaml"
      ;;
    verification-disabled)
      printf 'allowBuilds: {esbuild: true}\nverifyDepsBeforeRun: false\n' >>"$repo/pnpm-workspace.yaml"
      ;;
    skip-builds|needs-build|implicit-reinstall|registry-install|modern-allowlist|legacy-allowlist)
      printf '%s\n' '{"dependencies":{"esbuild":"0.28.0"},"scripts":{"test":"cat ./src/test.ts"}}' >"$repo/package.json"
      cat >"$repo/pnpm-lock.yaml" <<'YAML'
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      esbuild:
        specifier: 0.28.0
        version: 0.28.0
packages:
  esbuild@0.28.0:
    resolution: {integrity: sha512-sNR9MHpXSUV/XB4zmsFKN+QgVG82Cc7+/aaxJ8Adi8hyOac+EXptIp45QBPaVyX3N70664wRbTcLTOemCAnyqw==}
snapshots:
YAML
      case "$variant" in
        registry-install|*-allowlist) printf '  esbuild@0.28.0: {}\n' >>"$repo/pnpm-lock.yaml" ;;
        *) printf '  esbuild@0.28.0:\n    requiresBuild: true\n' >>"$repo/pnpm-lock.yaml" ;;
      esac
      case "$variant" in
        modern-allowlist) printf 'allowBuilds: {esbuild: true}\n' >>"$repo/pnpm-workspace.yaml" ;;
        legacy-allowlist) printf 'onlyBuiltDependencies: [esbuild]\n' >>"$repo/pnpm-workspace.yaml" ;;
      esac
      ;;
  esac
  case "$variant" in
    action-install|runner|mixed-runner*|manager-conflict|boot-config|npm-ci-prefix)
      printf '%s\n' 'web src/other.ts # reason: the project check reads this source' >"$repo/.github/ci-lanes.conf" ;;
  esac
  git -C "$repo" add -A
  git -C "$repo" commit -qm "pnpm proof fixture $variant"
done <<'ROWS'
registry-install|pnpm install --frozen-lockfile
importer-meta|pnpm install --frozen-lockfile
peer-lock|pnpm install --frozen-lockfile
boot-lock|pnpm install --frozen-lockfile
boot-config|pnpm install --frozen-lockfile --ignore-scripts
boot-mismatch|pnpm install --frozen-lockfile
peer-unresolved|pnpm install --frozen-lockfile
invalid-pin|pnpm install --frozen-lockfile
action-install|pnpm install --frozen-lockfile --ignore-scripts
runner|pnpm install --frozen-lockfile --ignore-scripts
mixed-runner|pnpm install --frozen-lockfile --ignore-scripts
mixed-runner-opaque-prefix|pnpm install --frozen-lockfile --ignore-scripts
mixed-runner-continued|pnpm install --frozen-lockfile --ignore-scripts
manager-conflict|pnpm install --frozen-lockfile
dev-manager-conflict|pnpm install --frozen-lockfile
manager-old|pnpm install --frozen-lockfile
manager-missing|pnpm install --frozen-lockfile
npm-ci-prefix|pnpm run test
modern-allowlist|pnpm install --frozen-lockfile
legacy-allowlist|pnpm install --frozen-lockfile
skip-builds|pnpm install --frozen-lockfile --ignore-scripts
needs-build|pnpm install --frozen-lockfile
implicit-reinstall|pnpm install --frozen-lockfile --ignore-scripts\n      - run: pnpm run test
hook|pnpm install --frozen-lockfile --ignore-scripts
local|pnpm install --frozen-lockfile --ignore-scripts
lifecycle|pnpm install --frozen-lockfile
workspace-link|pnpm install --frozen-lockfile --ignore-scripts
workspace-glob|pnpm install --frozen-lockfile --ignore-scripts
verification-disabled|pnpm run test
exec|pnpm exec cat ./src/test.ts
ROWS

# Each variant of that job, as branch fixture-LABEL: its rows edit it in
# order, and a file a row names that is absent starts empty.
while IFS='|' read -r variant file old new; do
  if git -C "$repo" rev-parse -q --verify "refs/heads/fixture-$variant" >/dev/null; then
    git -C "$repo" checkout -q "fixture-$variant"
  else
    git -C "$repo" checkout -qb "fixture-$variant" "$pnpm_setup_base"
  fi
  mkdir -p "$(dirname "$repo/$file")"
  touch "$repo/$file"
  edit_file "$repo/$file" "$old" "$new"
  git -C "$repo" add -A
  git -C "$repo" commit -qm "$variant"
done <<'ROWS'
pnpm-variant-input|.github/workflows/ci.yml|node-version-file: .nvmrc|registry-url: https://npm.pkg.github.com
pnpm-variant-volta|.github/workflows/ci.yml|node-version-file: .nvmrc|node-version-file: tools/node.json
pnpm-variant-volta|tools/node.json||{"volta":{"extends":"../tooling.json"}}\n
pnpm-variant-newline|.github/workflows/ci.yml|node-version-file: .nvmrc|node-version-file: |\n            .nvmrc\n            .node-version
pnpm-variant-pnpm|.github/workflows/ci.yml|      - run: bash ./tools/test.sh\n|      - run: bash ./tools/test.sh\n      - run: pnpm test\n
pnpm-variant-pnpm|package.json|"test":"jest"|"test":"cat ./tools/fixture.txt"
pnpm-variant-pnpm|tools/fixture.txt||true\n
pnpm-variant-pnpm|pnpm-workspace.yaml|esbuild: true|prisma: true
pnpm-variant-pnpm|prisma/schema.prisma||model User {}\n
ROWS

# Use one gated job so its verdict depends only on its own reads.
git -C "$repo" checkout -qb fixture-literal-job "$static_base"
write_workflow web-only >"$repo/.github/workflows/ci.yml"
edit_workflow '      - working-directory: web\n        run: ./node_modules/.bin/vitest run\n' \
  '      - run: cat ./tools/input.sh\n'
git -C "$repo" rm -q -- .github/ci-lanes.conf
printf '%s\n' 'setting' >"$repo/tools/ci.config"
printf '%s\n' 'source ./tools/env-lib.sh' >"$repo/tools/step-env.sh"
printf '%s\n' 'true' >"$repo/tools/env-lib.sh"
printf '%s\n' 'cat ./tools/input.sh' >"$repo/tools/check-fixed.sh"
mkdir -p "$repo/tools/bin"
printf '%s\n' '#!/bin/bash' '/usr/bin/cat ./tools/path-input.config "$@"' >"$repo/tools/bin/cat"
chmod +x "$repo/tools/bin/cat"
printf '%s\n' 'setting' >"$repo/tools/path-input.config"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a shell job with no overlapping lane reads'
literal_job_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-runner-render "$agent_pair_base"
write_workflow web-only >"$repo/.github/workflows/ci.yml"
runner_web='    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - working-directory: web\n        run: ./node_modules/.bin/vitest run\n'
runner_fallback='    runs-on: ${{ vars.CI_RUNNER_8V || '\''ubuntu-latest'\'' }}\n    steps:\n'
# Memsira workflow at c6949741408bb270a5c6d4053669232ddd87b132, run 49259133585.
runner_prep='      - name: Free disk space (GitHub-hosted fallback only)\n        if: ${{ !vars.CI_RUNNER_8V }}\n        uses: lumbroso-commons/free-disk-space@ceedf095f4ec1a097402bc6bd80831f2e1a6fde6 # v2.0.0\n        with:\n          preinstalled-runtimes: false\n          android: true\n          dotnet: true\n          haskell: true\n          large-packages: false\n          docker-images: true\n          swap-storage: false\n'
runner_read='      - uses: actions/checkout@v7\n      - run: cat ./.agents/skills/math/scripts/check.sh\n'
edit_workflow "$runner_web" "$runner_fallback$runner_prep$runner_read"
# A separate lane reaches the inventory so the global gate stays open even
# when web misses. Its claim cannot select web.
printf '%s\n' 'inventory .kendex-generated.json # reason: the inventory check reads the inventory' \
  'web .codex/agents/auditor.toml # reason: the web check reads the Codex agent' \
  >"$repo/.github/ci-lanes.conf"
git -C "$repo" commit -qam 'a fallback-only disk cleanup precedes the web check'
git -C "$repo" checkout -qb fixture-runner-render-shell
edit_workflow "$runner_prep" '      - if: ${{ !vars.CI_RUNNER_8V }}\n        run: printf "%s" "$RUNNER_OS"\n'
git -C "$repo" commit -qam 'a gated shell step reads the selected runner'
git -C "$repo" checkout -qb fixture-runner-render-shape fixture-runner-render
edit_workflow "$runner_prep" '      - uses: dtolnay/rust-toolchain@stable\n'
git -C "$repo" commit -qam 'the fallback runner has a claim-backed toolchain action'
git -C "$repo" checkout -qb fixture-runner-render-no-claim fixture-runner-render
sed -n '/^inventory /p' "$repo/.github/ci-lanes.conf" >"$SANDBOX/inventory-claim"
mv "$SANDBOX/inventory-claim" "$repo/.github/ci-lanes.conf"
git -C "$repo" commit -qam 'the fallback runner has no web claim'
git -C "$repo" checkout -qb fixture-runner-render-temp-undeclared fixture-runner-render
runner_scratch='      - run: |\n          mkdir -p "$RUNNER_TEMP/bin"\n'
edit_workflow "$runner_prep" '' "$runner_read" "$runner_read$runner_scratch"
git -C "$repo" commit -qam 'the web check uses the runner scratch directory'
git -C "$repo" checkout -qb fixture-runner-render-temp-fresh
printf 'HARNESS_CI_FRESH_RUNNER_VARS = "CI_RUNNER_8V"\n' >>"$repo/kendex.settings.toml"
git -C "$repo" commit -qam 'declare the fallback runner fresh on the base'
git -C "$repo" checkout -qb fixture-runner-render-temp-tail
edit_workflow "$runner_scratch" "$runner_scratch"'          cat ./.github/agents/auditor.agent.md\n'
git -C "$repo" commit -qam 'the scratch command precedes a checkout read in the same step'
git -C "$repo" checkout -qb fixture-runner-render-temp-unsupported fixture-runner-render-temp-fresh
edit_workflow "$runner_fallback" "${runner_fallback/ubuntu-latest/macos-latest}"
git -C "$repo" commit -qam 'an unsupported fallback label cannot prove a fresh Ubuntu runner'
git -C "$repo" checkout -qb fixture-runner-render-fresh-condition fixture-runner-render
printf 'HARNESS_CI_FRESH_RUNNER_VARS = "CI_RUNNER_8V"\n' >>"$repo/kendex.settings.toml"
git -C "$repo" commit -qam 'a fresh-runner declaration does not evaluate the disk cleanup condition'

while IFS='|' read -r variant old new; do
  git -C "$repo" checkout -qb "fixture-$variant" "$literal_job_base"
  edit_workflow "$old" "$new"
  case "$variant" in
    *-computed|literal-job-path|literal-runner-os|literal-runner-arch|literal-runner-shell|literal-runner-label|literal-runner-fixed-after-pnpm)
      printf '%s\n' 'web tools/ci.config # reason: the web check reads its protected setting' \
        >"$repo/.github/ci-lanes.conf"
      if [ "$variant" = literal-runner-fixed-after-pnpm ]; then
        # Reach the pnpm refusal before the reader can rule out the later script.
        printf 'HARNESS_CI_FRESH_RUNNER_VARS = "CI_RUNNER_2V"\n' >>"$repo/kendex.settings.toml"
      fi ;;
    literal-runner-script-args)
      printf '%s\n' '#!/usr/bin/env bash' 'echo "Checking the runner config"' \
        'cat "./tools/${RUNNER_ARCH}.config"' >"$repo/tools/check-runner.sh"
      printf '%s\n' 'web tools/X64.config # reason: the check uses the X64 runner config' \
        >"$repo/.github/ci-lanes.conf"
      printf '%s\n' 'runner config' >"$repo/tools/ARM64.config"
      printf '%s\n' 'runner config' >"$repo/tools/X64.config" ;;
  esac
  git -C "$repo" add -A
  git -C "$repo" commit -qm "$variant"
done <<'ROWS'
literal-matrix|    runs-on: ubuntu-latest\n|    strategy:\n      matrix:\n        os: [ubuntu-latest, macos-latest]\n        include:\n          - os: ubuntu-latest\n            config: tools/ci.config\n    runs-on: ${{ matrix.os }}\n
literal-matrix-computed|    runs-on: ubuntu-latest\n|    strategy:\n      matrix: ${{ fromJSON(vars.MATRIX) }}\n    runs-on: ubuntu-latest\n
literal-runner-fallback|    runs-on: ubuntu-latest\n|    strategy:\n      matrix:\n        suite: [web]\n    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n
literal-runner-fallback-no-matrix|    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n|    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n    steps:\n      - uses: actions/checkout@v7\n      - run: bash ./tools/check-fixed.sh\n
literal-runner-os|    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n|    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n    steps:\n      - uses: actions/checkout@v7\n      - if: runner.os == 'Linux'\n        run: cat ./tools/input.sh\n
literal-runner-arch|    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n|    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n    steps:\n      - uses: actions/checkout@v7\n      - env:\n          ARCH: ${{ runner['arch'] }}\n        run: cat ./tools/input.sh\n
literal-runner-shell|    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n|    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat "./tools/${RUNNER_OS}.config"\n
literal-runner-script-args|    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n|    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n    steps:\n      - uses: actions/checkout@v7\n      - run: bash ./tools/check-runner.sh --check\n
literal-runner-fixed-after-pnpm|    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n|    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n    steps:\n      - uses: actions/checkout@v7\n      - run: pnpm install --frozen-lockfile\n      - run: bash ./tools/check-fixed.sh\n
literal-runner-label|    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n|    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n    steps:\n      - uses: actions/checkout@v7\n      - if: ${{ vars.CI_RUNNER_2V == 'ubuntu-latest' }}\n        run: cat ./tools/input.sh\n
literal-runner-computed|    runs-on: ubuntu-latest\n|    runs-on: ${{ vars.CI_RUNNER_2V }}\n
literal-step|      - run: cat ./tools/input.sh\n|      - if: ${{ 'ci' == 'ci' }}\n        env:\n          BASH_ENV: ./tools/step-env.sh\n        run: cat ./tools/input.sh\n
literal-step-if-computed|      - run: cat ./tools/input.sh\n|      - if: ${{ vars.RUN_CHECK }}\n        run: cat ./tools/input.sh\n
literal-step-env-computed|      - run: cat ./tools/input.sh\n|      - env:\n          CI_CONFIG: ${{ vars.CI_CONFIG }}\n        run: cat ./tools/input.sh\n
literal-job-env|    runs-on: ubuntu-latest\n|    env:\n      CI_CONFIG: tools/ci.config\n    runs-on: ubuntu-latest\n
literal-job-env-computed|    runs-on: ubuntu-latest\n|    env:\n      CI_CONFIG: ${{ vars.CI_CONFIG }}\n    runs-on: ubuntu-latest\n
literal-job-path|    runs-on: ubuntu-latest\n|    env:\n      PATH: tools/bin\n    runs-on: ubuntu-latest\n
ROWS
git -C "$repo" checkout -qb fixture-literal-runner-script-read fixture-literal-runner-script-args
edit_workflow '      - run: bash ./tools/check-runner.sh --check\n' \
  '      - run: bash ./tools/check-runner.sh\n'
git -C "$repo" commit -qam 'a supported shell invocation reads its runner in the script body'
git -C "$repo" checkout -qb fixture-literal-runner-script-early fixture-literal-runner-script-args
edit_workflow '      - run: bash ./tools/check-runner.sh --check\n' \
  '      - run: true\n        continue-on-error: true\n      - run: bash ./tools/check-runner.sh --check\n'
git -C "$repo" commit -qam 'a step refusal occurs before the runner-dependent shell script'

# The scanner's cache inputs and executable setup have different effects.
runner_cache_steps=$(cat <<'YAML'
    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}
    steps:
      - uses: actions/checkout@v7
      - uses: actions/cache/restore@v5
        with:
          path: ${{ runner.temp }}/gitleaks
          key: gitleaks-${{ runner.os }}-${{ runner.arch }}-${{ hashFiles('tools/check-fixed.sh') }}
YAML
)
runner_cache_run='      - run: cat ./tools/input.sh'
for variant in restore install derived-path; do
  git -C "$repo" checkout -qb "fixture-literal-runner-cache-$variant" "$literal_job_base"
  steps="$runner_cache_steps"
  case "$variant" in
    install)
      steps+=$'\n'$(cat <<'YAML'
      - run: |
          .agents/skills/commit-guards/scripts/install-gitleaks "$RUNNER_TEMP/gitleaks"
          echo "$RUNNER_TEMP/gitleaks" >> "$GITHUB_PATH"
YAML
      ) ;;
    derived-path)
      steps="${steps/runner.temp/runner.os}" ;;
  esac
  edit_workflow '    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n' \
    "$steps"$'\n'"$runner_cache_run"$'\n'
  git -C "$repo" commit -qam "scanner cache $variant"
done

# HTIO-57's checkout ref and Node setup, with a script-free install.
git -C "$repo" checkout -qb fixture-npm "$literal_job_base"
edit_workflow '      - uses: actions/checkout@v7\n      - run: cat ./tools/input.sh\n' \
  '      - uses: actions/checkout@v7\n        with:\n          ref: ${{ github.sha }}\n      - uses: actions/setup-node@v7\n        with:\n          node-version: 24\n          cache: npm\n      - run: npm ci\n'
printf '%s\n' '{"private":true}' >"$repo/package.json"
printf '%s\n' '{"lockfileVersion":3,"packages":{"":{}}}' >"$repo/package-lock.json"
printf '%s\n' 'setting' >"$repo/tools/check.config"
printf '%s\n' 'setting' >"$repo/tools/npm-input.config"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a script-free npm install'
npm_base="$(git -C "$repo" rev-parse HEAD)"

while IFS='|' read -r variant file old new; do
  git -C "$repo" checkout -qb "fixture-$variant" "$npm_base"
  touch "$repo/$file"
  edit_file "$repo/$file" "$old" "$new"
  case "$variant" in
    npm-lifecycle)
      printf '%s\n' '{"optionalDependencies":{"fsevents":"2.3.3"}}' >"$repo/package.json"
      edit_workflow '    runs-on: ubuntu-latest\n' '    runs-on: macos-latest\n' ;;
    npm-preload)
      mkdir -p "$repo/web/tools"
      printf '%s\n' 'require("node:fs").readFileSync("../tools/npm-input.config")' >"$repo/web/tools/node-setup.js" ;;
    npm-prefixed-install)
      printf '%s\n' '{"scripts":{"postinstall":"cat ../tools/npm-input.config"}}' >"$repo/web/package.json"
      printf '%s\n' '{"lockfileVersion":3,"packages":{"":{}}}' >"$repo/web/package-lock.json" ;;
    npm-global-option)
      printf '%s\n' '{"scripts":{"test":"cat ./tools/npm-input.config"}}' >"$repo/package.json" ;;
    npm-script-retained)
      printf '%s\n' '{"scripts":{"check:vercel":"cat ./tools/check.config"}}' >"$repo/package.json" ;;
    npm-project-lifecycle)
      edit_workflow '      - run: npm ci\n' '      - run: echo Checking\n      - run: npm ci --no-audit\n' ;;
    npm-legacy-lock)
      edit_workflow '      - run: npm ci\n' '      - run: echo Checking\n      - run: npm ci\n' ;;
  esac
  printf '%s\n' 'web tools/check.config # reason: the check reads the Vercel setting' \
    >"$repo/.github/ci-lanes.conf"
  git -C "$repo" add -A
  git -C "$repo" commit -qm "$variant"
done <<'ROWS'
npm-config-claim|.npmrc||legacy-peer-deps=true\n
npm-lifecycle|package-lock.json|{"":{}}|{"":{"optionalDependencies":{"fsevents":"2.3.3"}},"node_modules/fsevents":{"version":"2.3.3","resolved":"https://registry.npmjs.org/fsevents/-/fsevents-2.3.3.tgz","hasInstallScript":true,"optional":true,"os":["darwin"]}}
npm-legacy-lock|package-lock.json|{"lockfileVersion":3,"packages":{"":{}}}|{"lockfileVersion":1,"dependencies":{}}
npm-project-lifecycle|package.json|{"private":true}|{"scripts":{"postinstall":"cat ./tools/npm-input.config"}}
npm-preload|.github/workflows/ci.yml|      - run: npm ci\n|      - run: echo Checking\n      - working-directory: web\n        env:\n          NODE_OPTIONS: --require ./tools/node-setup\n        run: npm ci\n
npm-prefixed-install|.github/workflows/ci.yml|      - run: npm ci\n|      - run: npm ci --prefix web\n
npm-global-option|.github/workflows/ci.yml|      - run: npm ci\n|      - run: echo Checking\n      - run: npm --silent test\n
npm-unsupported-invocation|.github/workflows/ci.yml|      - run: npm ci\n|      - run: npm ci --no-audit\n
npm-script-retained|.github/workflows/ci.yml|      - run: npm ci\n|      - run: npm ci\n      - run: echo Checking\n      - run: npm run-script check:vercel\n
vercel-retained|.github/workflows/ci.yml|      - run: npm ci\n|      - run: npm ci\n      - run: echo Checking\n      - run: vercel build\n
vercel-after-pnpm|.github/workflows/ci.yml|      - run: npm ci\n|      - run: npm ci\n      - run: pnpm install --frozen-lockfile\n      - run: vercel build\n
ROWS

git -C "$repo" checkout -qb fixture-npm-install-script "$npm_base"
printf '%s\n' '{"scripts":{"postinstall":"cat ./tools/npm-input.config"}}' >"$repo/package.json"
git -C "$repo" add -A
git -C "$repo" commit -qm 'npm ci runs a literal postinstall script'
npm_install_script_base="$(git -C "$repo" rev-parse HEAD)"

git -C "$repo" checkout -qb fixture-npm-fresh-undeclared "$npm_install_script_base"
edit_workflow 'jobs:\n' 'env:\n  NODE_VERSION: 24.19.0\njobs:\n'
edit_workflow '    runs-on: ubuntu-latest\n' '    runs-on: ${{ vars.CI_RUNNER_2V || '\''ubuntu-latest'\'' }}\n'
edit_workflow '      - run: npm ci\n' \
  '      - uses: actions/setup-node@v7\n        with:\n          node-version: ${{ env.NODE_VERSION }}\n      - run: npm ci\n'
git -C "$repo" commit -qam 'npm lifecycle proof needs a fresh Ubuntu runner'
git -C "$repo" checkout -qb fixture-npm-fresh-declared
printf 'HARNESS_CI_FRESH_RUNNER_VARS = "CI_RUNNER_2V"\n' >>"$repo/kendex.settings.toml"
git -C "$repo" commit -qam 'attest runner freshness for the npm job'

git -C "$repo" checkout -qb fixture-npm-install-step-env "$npm_install_script_base"
edit_workflow '      - run: npm ci\n' \
  '      - env:\n          EVENT: ${{ github.event_name }}\n        run: true\n      - run: npm ci\n'
git -C "$repo" commit -qam 'job metadata precedes a proved npm lifecycle read'

git -C "$repo" checkout -qb fixture-npm-run "$npm_base"
edit_workflow '      - run: npm ci\n' '      - working-directory: npm-project\n        run: npm run check:input\n'
mkdir -p "$repo/npm-project/tools"
printf '%s\n' '{"scripts":{"precheck:input":"cat ../tools/npm-pre.config","check:input":"./tools/check-npm.sh","postcheck:input":"cat ../tools/npm-post.config"}}' \
  >"$repo/npm-project/package.json"
printf 'setting\n' >"$repo/tools/npm-pre.config"
printf 'setting\n' >"$repo/tools/npm-post.config"
printf '%s\n' '#!/usr/bin/env bash' 'cat ../tools/npm-input.config' >"$repo/npm-project/tools/check-npm.sh"
chmod +x "$repo/npm-project/tools/check-npm.sh"
git -C "$repo" add -A
git -C "$repo" commit -qm 'npm run invokes a tracked shell script'
npm_run_base="$(git -C "$repo" rev-parse HEAD)"

npm_run_step='      - working-directory: npm-project\n        run: npm run check:input\n'
npm_ci_step='      - working-directory: npm-project\n        run: npm ci\n'
npm_unrelated_claim='web tools/check.config # reason: the check reads the shared configuration'
git -C "$repo" checkout -qb fixture-npm-run-claimed "$npm_run_base"
edit_workflow "$npm_run_step" "      - run: true\n        continue-on-error: true\n$npm_run_step"
printf '%s\n' "$npm_unrelated_claim" >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a nonmatching claim stands beside proved npm reads'
npm_claimed_base="$(git -C "$repo" rev-parse HEAD)"

git -C "$repo" checkout -qb fixture-npm-run-claimed-prefix "$npm_claimed_base"
npm_prefix_steps='      - uses: actions/setup-node@v7\n        with:\n          node-version-file: tools/npm-node-version\n      - run: bash ./tools/npm-prefix.sh\n'
edit_workflow "$npm_run_step" "$npm_prefix_steps$npm_run_step"
printf '24\n' >"$repo/tools/npm-node-version"
printf '%s\n' 'cat ./tools/npm-prefix.config' >"$repo/tools/npm-prefix.sh"
printf 'setting\n' >"$repo/tools/npm-prefix.config"
git -C "$repo" add -A
git -C "$repo" commit -qm 'proved setup and shell prefixes precede the named script'
npm_claimed_prefix_base="$(git -C "$repo" rev-parse HEAD)"

git -C "$repo" checkout -qb fixture-npm-run-claimed-tail "$npm_claimed_prefix_base"
edit_workflow "$npm_prefix_steps$npm_run_step" "$npm_run_step$npm_prefix_steps"
git -C "$repo" commit -qam 'proved setup and shell reads follow the last npm step'
npm_claimed_tail_base="$(git -C "$repo" rev-parse HEAD)"

git -C "$repo" checkout -qb fixture-npm-run-claimed-incomplete "$npm_claimed_tail_base"
edit_workflow "      - run: true\n        continue-on-error: true\n$npm_run_step" "$npm_run_step      - run: cd ..\n"
git -C "$repo" commit -qam 'an opaque step follows a named run and precedes the remaining readers'

git -C "$repo" checkout -qb fixture-npm-install-script-incomplete "$npm_install_script_base"
edit_workflow '      - run: npm ci\n' '      - run: npm ci\n      - run: cd ..\n      - run: cat ./tools/npm-after.config\n'
printf 'setting\n' >"$repo/tools/npm-after.config"
printf '%s\n' "$npm_unrelated_claim" >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'an opaque step follows a project install hook'

git -C "$repo" checkout -qb fixture-npm-computed-directory "$npm_claimed_base"
edit_workflow "      - run: true\n        continue-on-error: true\n$npm_run_step" \
  '      - run: cat ./tools/npm-input.config\n      - working-directory: ${{ github.workspace }}/npm-project\n        run: npm ci\n'
git -C "$repo" commit -qam 'a computed install directory follows a literal read'

git -C "$repo" checkout -qb fixture-npm-selected-install "$npm_run_base"
edit_workflow "$npm_run_step" "$npm_ci_step$npm_run_step"
printf '%s\n' '{"lockfileVersion":1,"dependencies":{}}' >"$repo/package-lock.json"
printf '%s\n' '{"lockfileVersion":3,"packages":{"":{}}}' >"$repo/npm-project/package-lock.json"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a nested npm install selects its own lock'

git -C "$repo" checkout -qb fixture-npm-selected-install-claim
edit_workflow "$npm_ci_step$npm_run_step" "      - run: echo Checking\n$npm_ci_step"
printf '%s\n' "$npm_unrelated_claim" >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'an opaque step and unrelated ancestor lock leave the selected install claim intact'

git -C "$repo" checkout -qb fixture-npm-installed-bin fixture-npm-selected-install
edit_file "$repo/npm-project/package.json" '{"scripts":' '{"devDependencies":{"semver":"7.7.2"},"scripts":'
printf '%s\n' '{"lockfileVersion":3,"packages":{"":{"devDependencies":{"semver":"7.7.2"}},"node_modules/semver":{"version":"7.7.2","resolved":"https://registry.npmjs.org/semver/-/semver-7.7.2.tgz","bin":{"semver":"bin/semver.js"}}}}' \
  >"$repo/npm-project/package-lock.json"
printf '%s\n' "$npm_unrelated_claim" >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a dependency install can populate the executable search path'

git -C "$repo" checkout -qb fixture-npm-context-same-step fixture-npm-selected-install
npm_same_step='      - working-directory: npm-project\n        run: |\n          cd ..\n          npm ci\n'
edit_workflow "$npm_ci_step$npm_run_step" "$npm_same_step"
printf '%s\n' '{"scripts":{"postinstall":"cat ./tools/npm-input.config"}}' >"$repo/package.json"
printf '%s\n' '{"lockfileVersion":3,"packages":{"":{}}}' >"$repo/package-lock.json"
printf '%s\n' "$npm_unrelated_claim" >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'an opaque line can change the install project in the same run block'

git -C "$repo" checkout -qb fixture-npm-context-compound fixture-npm-context-same-step
edit_workflow "$npm_same_step" \
  '      - run: true\n        continue-on-error: true\n      - working-directory: npm-project\n        run: |\n          npm ci && cd ..\n          npm ci\n'
git -C "$repo" commit -qam 'a compound install changes the project behind a shape refusal'

git -C "$repo" checkout -qb fixture-npm-context-checkout-path "$npm_install_script_base"
edit_workflow '          ref: ${{ github.sha }}\n' '          ref: ${{ github.sha }}\n          path: subject\n' \
  '          cache: npm\n      - run: npm ci\n' '      - working-directory: subject\n        run: npm ci\n'
printf '%s\n' "$npm_unrelated_claim" >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'checkout places the install project outside the reader layout'

git -C "$repo" checkout -qb fixture-npm-context-removed fixture-npm-selected-install
edit_workflow "$npm_ci_step$npm_run_step" "      - run: true\n        continue-on-error: true\n$npm_ci_step"
printf '%s\n' '{"scripts":{"postinstall":"cat ../tools/npm-input.config"}}' >"$repo/npm-project/package.json"
printf '%s\n' "$npm_unrelated_claim" >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'an early shape refusal precedes a literal npm ci working directory'

while IFS='|' read -r variant binary; do
  git -C "$repo" checkout -qb "fixture-$variant" "$npm_run_base"
  if [ -n "$binary" ]; then
    mkdir -p "$repo/$(dirname "$binary")"
    printf '%s\n' '#!/bin/sh' 'cat ../tools/npm-input.config' >"$repo/$binary"
    chmod +x "$repo/$binary"
    git -C "$repo" add -f -- "$binary"
  else
    printf '%s\n' '{"scripts":{"check:input":"cat \"$NPM_INPUT\""}}' >"$repo/npm-project/package.json"
  fi
  printf '%s\n' "$npm_unrelated_claim" >"$repo/.github/ci-lanes.conf"
  git -C "$repo" add -A
  git -C "$repo" commit -qm "$variant"
done <<'ROWS'
npm-package-bin|npm-project/node_modules/.bin/cat
npm-ancestor-bin|node_modules/.bin/cat
npm-helper-bin|npm-project/node_modules/.bin/bash
npm-computed-script|
ROWS

# npm v3 records a file: dependency's hook on the link target.
git -C "$repo" checkout -qb fixture-npm-linked-lifecycle "$npm_base"
edit_workflow '      - run: npm ci\n' '      - run: echo Checking\n      - run: npm ci\n'
printf '%s\n' '{"dependencies":{"shared":"file:./shared"}}' >"$repo/package.json"
printf '%s\n' '{"lockfileVersion":3,"packages":{"":{"dependencies":{"shared":"file:./shared"}},"node_modules/shared":{"resolved":"shared","link":true},"shared":{"version":"1.0.0","hasInstallScript":true}}}' \
  >"$repo/package-lock.json"
mkdir -p "$repo/shared"
printf '%s\n' '{"name":"shared","version":"1.0.0","scripts":{"postinstall":"cat ../tools/npm-input.config"}}' \
  >"$repo/shared/package.json"
printf '%s\n' 'web tools/check.config # reason: the check reads the Vercel setting' >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a linked dependency has an install hook'
# HTIO-57's ci.yml gates: each lane also runs only in the merge queue. The
# unguarded copy drops the classifier-failure fallback.
for shape in event-gate event-gate-unguarded; do
  git -C "$repo" checkout -qb "fixture-$shape" "$static_base"
  python3 - "$repo/.github/workflows/ci.yml" "$shape" <<'PY'
from pathlib import Path
import sys
path, shape = Path(sys.argv[1]), sys.argv[2]
old = "${{ !cancelled() && (needs.changes.result != 'success' || ("
new = "${{ !cancelled() && github.event_name == 'merge_group' && (" + (
    "(" if shape == "event-gate-unguarded" else "needs.changes.result != 'success' || (")
source = path.read_text()
assert old in source
path.write_text(source.replace(old, new))
PY
  git -C "$repo" commit -qam "$shape"
done
# The output mappings, output steps and gates come from vg main 478029ef,
# .github/workflows/ci.yml. Literal commands isolate gate reach from job reads.
git -C "$repo" checkout -qb fixture-vg-gates "$static_base"
git -C "$repo" rm -q -- .github/ci-lanes.conf
cat >"$repo/.github/workflows/ci.yml" <<'YAML'
name: CI
on: [pull_request, merge_group]
jobs:
  changes:
    runs-on: ubuntu-latest
    outputs:
      change_class: ${{ steps.classify.outputs.change_class }}
      lanes: ${{ steps.classify.outputs.lanes }}
      lane_guards: ${{ steps.lanes.outputs.lane_guards }}
      lane_test: ${{ steps.lanes.outputs.lane_test }}
      declaration_changed: ${{ steps.declaration.outputs.declaration_changed }}
    steps:
      - id: classify
        uses: vanillagreencom/kendex/.github/actions/change-class@main
      - id: lanes
        env:
          LANE_VERDICTS: ${{ steps.classify.outputs.lane_verdicts }}
        run: printf '%s\n' "$LANE_VERDICTS" >>"$GITHUB_OUTPUT"
      - id: declaration
        env:
          CHANGED_PATHS: ${{ steps.classify.outputs.changed_paths }}
          LANES_CAUSE: ${{ steps.classify.outputs.lanes_cause }}
        run: |
          changed=false
          if [ "$LANES_CAUSE" != queue-only ] && grep -qxF .github/ci-lanes.conf <<<"$CHANGED_PATHS"; then changed=true; fi
          echo "declaration_changed=$changed" >>"$GITHUB_OUTPUT"
  guards:
    needs: changes
    if: ${{ !cancelled() && (needs.changes.result != 'success' || (github.event_name == 'merge_group' && needs.changes.outputs.change_class != 'render') || (needs.changes.outputs.lanes != 'false' && needs.changes.outputs.lane_guards != 'false')) }}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - run: cat ./tools/peer.sh
  test:
    needs: changes
    if: ${{ !cancelled() && (needs.changes.result != 'success' || needs.changes.outputs.declaration_changed == 'true' || (needs.changes.outputs.lanes != 'false' && needs.changes.outputs.lane_test != 'false')) }}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - run: cat ./tools/check.sh
YAML
git -C "$repo" commit -qam 'vg guards and test allow workflow exceptions beside lane reach'
vg_gates_base="$(git -C "$repo" rev-parse HEAD)"

# Reuse the consumer-shaped gate with public synthetic scanner steps. The
# positive path reads the actual shipped installer under committed ownership.
scanner_installer=.agents/skills/commit-guards/scripts/install-gitleaks
git -C "$repo" checkout -qb fixture-scanner-direct "$vg_gates_base"
mkdir -p "$repo/${scanner_installer%/*}"
install -m 755 "$root/skills/commit-guards/scripts/install-gitleaks" "$repo/$scanner_installer"
printf '%s\n' true >"$repo/tools/check-fixed.sh"
python3 - "$repo" "$scanner_installer" <<'PY'
import json
from pathlib import Path
import sys

repo = Path(sys.argv[1])
inventory = repo / ".kendex-generated.json"
inventory.write_text(json.dumps([*json.loads(inventory.read_text()), sys.argv[2]]) + "\n")
lock = repo / ".kendex-lock.json"
record = json.loads(lock.read_text())
record["entries"]["skill:commit-guards:codex"] = {
    "sourceRepo": "vanillagreencom/kendex",
    "emitted": {"paths": [".agents/skills/commit-guards"]},
}
lock.write_text(json.dumps(record) + "\n")
PY
scanner_steps=$(cat <<'YAML'
    runs-on: ${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}
    steps:
      - uses: actions/checkout@v7
      - run: cat ./tools/check-fixed.sh
      - shell: bash
        run: |
          .agents/skills/commit-guards/scripts/install-gitleaks "$RUNNER_TEMP/gitleaks"
          echo "$RUNNER_TEMP/gitleaks" >> "$GITHUB_PATH"
      - run: cat ./tools/check.sh
YAML
)
edit_workflow '    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: cat ./tools/check.sh\n' \
  "$scanner_steps"$'\n'
git -C "$repo" add -A
git -C "$repo" commit -qm 'a verified scanner before the test lane'
scanner_base="$(git -C "$repo" rev-parse HEAD)"
scanner_node_setup='      - uses: actions/setup-node@v7\n        with:\n          node-version-file: .nvmrc\n'
scanner_node_no_auto='          package-manager-cache: false\n'
scanner_command='          .agents/skills/commit-guards/scripts/install-gitleaks "$RUNNER_TEMP/gitleaks"\n'
scanner_path_command='          echo "$RUNNER_TEMP/gitleaks" >> "$GITHUB_PATH"\n'
vitest_metadata_step='      - name: unit tests
        working-directory: web
        env:
          EVENT: ${{ github.event_name }}
          CLASSIFIED: ${{ needs.changes.result }}
          CHANGED_PATHS: ${{ needs.changes.outputs.changed_paths }}
          SHARD: ${{ matrix.shard }}
        run: ./node_modules/.bin/vitest run
'
vitest_shards='    strategy:\n      matrix:\n        shard: [1, 2]\n'
changed_paths_output='      changed_paths: ${{ steps.classify.outputs.changed_paths }}\n'
lanes_output='      lanes: ${{ steps.classify.outputs.lanes }}\n'
for variant in commented extra-command comment-expression step-env cached no-contract wrong-owner indirect attributes wrong-path implicit-shell opaque-prefix \
  setup-cache setup-cache-after setup-cache-off setup-cache-false setup-cache-pnpm; do
  git -C "$repo" checkout -qb "fixture-scanner-$variant" "$scanner_base"
  case "$variant" in
    commented)
      edit_workflow "$scanner_command" '          # Install the verified scanner.\n'"$scanner_command" \
        "$scanner_path_command" '          # Expose it to subsequent steps.\n'"$scanner_path_command" ;;
    extra-command)
      edit_workflow "$scanner_command" '          # Install the verified scanner.\n'"$scanner_command" \
        "$scanner_path_command" '          cat ./tools/check-fixed.sh\n'"$scanner_path_command" ;;
    comment-expression)
      edit_workflow "$scanner_command" '          # Runner note ${{ needs.changes.outputs.note }}\n'"$scanner_command" ;;
    step-env)
      edit_workflow '      - shell: bash\n        run: |\n' \
        '      - shell: bash\n        env:\n          EVENT: ${{ github.event_name }}\n        run: |\n' ;;
    cached)
      cache_step=$(cat <<'YAML'
      - uses: actions/cache/restore@55cc8345863c7cc4c66a329aec7e433d2d1c52a9
        with:
          path: ${{ runner.temp }}/gitleaks
          key: gitleaks-${{ runner.os }}-${{ runner.arch }}-${{ hashFiles('.agents/skills/commit-guards/scripts/install-gitleaks') }}
YAML
      )
      # The raw restore stays opaque even if the shell is implicit and a
      # reasoned lane claim exists for another file.
      edit_workflow '      - shell: bash\n        run: |\n' "$cache_step"$'\n      - run: |\n'
      printf '%s\n' 'test tools/input.sh # reason: the suite reads this input' >"$repo/.github/ci-lanes.conf" ;;
    no-contract)
      edit_file "$repo/$scanner_installer" '# kendex-ci-contract: gitleaks-runner-temp-v1\n' '' ;;
    wrong-owner)
      edit_file "$repo/.kendex-lock.json" '"sourceRepo": "vanillagreencom/kendex"' '"sourceRepo": "example/catalog"' ;;
    indirect)
      git -C "$repo" mv "$scanner_installer" tools/scanner-fixture
      ln -s ../../../../tools/scanner-fixture "$repo/$scanner_installer"
      [ -L "$repo/$scanner_installer" ] ;;
    attributes)
      printf '%s filter=scanner\n' "$scanner_installer" >"$repo/.gitattributes" ;;
    wrong-path)
      edit_workflow 'install-gitleaks "$RUNNER_TEMP/gitleaks"' 'install-gitleaks "$RUNNER_TEMP/other"' ;;
    implicit-shell)
      edit_workflow '      - shell: bash\n        run: |\n' '      - run: |\n' ;;
    opaque-prefix)
      edit_workflow '      - run: cat ./tools/check-fixed.sh\n' '      - uses: example/opaque@v1\n' ;;
    setup-cache)
      edit_workflow '      - run: cat ./tools/check-fixed.sh\n' "$scanner_node_setup" ;;
    setup-cache-after)
      edit_workflow '      - run: cat ./tools/check.sh\n' \
        "$scanner_node_setup$scanner_node_no_auto"'          cache: npm\n      - run: cat ./tools/check.sh\n'
      printf 'cache=/tmp/fixture-cache\n' >"$repo/.npmrc" ;;
    setup-cache-off)
      # VG's Node setup follows the commented scanner and precedes the unit
      # step. The public fixture uses a literal Vitest command and graph.
      edit_workflow "$lanes_output" "$lanes_output$changed_paths_output" \
        "    runs-on: \${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n    steps:\n" \
        "    runs-on: \${{ vars.CI_RUNNER_2V || 'ubuntu-latest' }}\n$vitest_shards    steps:\n" \
        "$scanner_command" '          # Install the verified scanner.\n'"$scanner_command" \
        '      - run: cat ./tools/check.sh\n' "$scanner_node_setup$scanner_node_no_auto$vitest_metadata_step" ;;
    setup-cache-false)
      edit_workflow '      - run: cat ./tools/check.sh\n' \
        "$scanner_node_setup$scanner_node_no_auto"'          cache: false\n      - run: cat ./tools/check.sh\n' ;;
    setup-cache-pnpm)
      edit_workflow '      - run: cat ./tools/check.sh\n' \
        '      - uses: pnpm/action-setup@v6\n        with:\n          version: 11.28.5\n          cache: true\n      - run: cat ./tools/check.sh\n'
      printf '%s\n' '{}' >"$repo/package.json"
      printf '%s\n' 'lockfileVersion: "9.0"' >"$repo/pnpm-lock.yaml" ;;
  esac
  case "$variant" in
    setup-cache|setup-cache-after|setup-cache-off|setup-cache-false)
      printf '%s\n' 24 >"$repo/.nvmrc"
      printf '%s\n' '{"packageManager":"npm@11.19.1"}' >"$repo/package.json"
      printf '%s\n' '{"lockfileVersion":3,"requires":true,"packages":{"":{}}}' >"$repo/package-lock.json" ;;
  esac
  git -C "$repo" add -A
  git -C "$repo" commit -qm "scanner $variant"
done

# Setup-node runs package-manager version probes even with caching disabled.
# npm's userconfig and Yarn's two rc formats can select a second file. The
# fixtures change those files without running them.
while IFS='|' read -r variant config setting input; do
  git -C "$repo" checkout -qb "fixture-scanner-setup-probe-$variant" fixture-scanner-setup-cache-off
  mkdir -p "$repo/$(dirname "$input")"
  printf '%s\n' "$setting" >"$repo/$config"
  : >"$repo/$input"
  if [ "$variant" = yarn-env ]; then
    edit_workflow '      - uses: actions/setup-node@v7\n' \
      '      - uses: actions/setup-node@v7\n        env:\n          YARN_CONFIG: tools/yarn-probe.yml\n'
  fi
  git -C "$repo" add -A
  git -C "$repo" commit -qm "setup-node version probe: $variant"
done <<'ROWS'
npm|.npmrc|userconfig=./tools/npm-probe.ini|tools/npm-probe.ini
yarn-classic|.yarnrc|yarn-path "./.yarn/releases/probe.cjs"|.yarn/releases/probe.cjs
yarn-modern|.yarnrc.yml|yarnPath: ./.yarn/releases/probe.cjs|.yarn/releases/probe.cjs
yarn-env|tools/yarn-probe.yml|yarnPath: ../.yarn/releases/probe.cjs|.yarn/releases/probe.cjs
ROWS

# The unit step passes CI metadata beside the literal Vitest command. A
# change to an unrelated module inside web/ proves the graph completed.
git -C "$repo" checkout -qb fixture-vitest-step-env "$static_base"
edit_workflow "$lanes_output" "$lanes_output$changed_paths_output" \
  '    steps:\n      - uses: actions/checkout@v7\n      - working-directory: web\n        run: ./node_modules/.bin/vitest run\n' \
  "$vitest_shards"'    steps:\n      - uses: actions/checkout@v7\n'"$vitest_metadata_step"
git -C "$repo" commit -qam 'Vitest step receives event, result, changed paths and shard'
while IFS='|' read -r variant new; do
  git -C "$repo" checkout -qb "fixture-vitest-step-env-$variant" fixture-vitest-step-env
  edit_workflow '          EVENT: ${{ github.event_name }}\n' "$new"$'\n'
  git -C "$repo" commit -qam "Vitest step metadata: $variant"
done <<'ROWS'
compound|          EVENT: ${{ github.event_name || 'push' }}
embedded|          EVENT: event-${{ github.event_name }}
adjacent|          EVENT: ${{ github.event_name }}${{ matrix.shard }}
unsupported|          EVENT: ${{ github.ref }}
path|          EVENT: /checkout/event.txt
option|          NODE_OPTIONS: -r./event.cjs
bash-env|          BASH_ENV: ${{ needs.changes.outputs.changed_paths }}
node-options|          NODE_OPTIONS: ${{ needs.changes.outputs.changed_paths }}
npm-config|          npm_config_userconfig: ${{ needs.changes.outputs.changed_paths }}
loader|          LD_PRELOAD: ${{ needs.changes.outputs.changed_paths }}
path-key|          PATH: ${{ needs.changes.outputs.changed_paths }}
ROWS

git -C "$repo" checkout -qb fixture-vitest-step-env-node-ca fixture-vitest-step-env
# Node reads the CA file at startup. The classifier fixture supplies only
# the workflow reference and a tracked path outside Vitest's graph.
# https://nodejs.org/api/cli.html#node_extra_ca_certsfile
edit_workflow '      changed_paths: ${{ steps.classify.outputs.changed_paths }}\n' \
  '      changed_paths: ${{ steps.classify.outputs.changed_paths }}\n      ca: ${{ steps.trust.outputs.path }}\n' \
  '  shell:\n' '      - id: trust\n        run: echo "path=../tools/ca-fixture.pem" >> "$GITHUB_OUTPUT"\n  shell:\n' \
  '          EVENT: ${{ github.event_name }}\n' '          NODE_EXTRA_CA_CERTS: ${{ needs.changes.outputs.ca }}\n'
printf 'Fixture CA input\n' >"$repo/tools/ca-fixture.pem"
git -C "$repo" add -A
git -C "$repo" commit -qm 'an unmodeled environment key selects a CA file outside Vitest'

# A consumer whose Rust and Vitest jobs the reader refuses keeps a reasoned
# claim for each, beside a shell lane it proves. The Vitest job reads a file
# before the step the reader refuses.
git -C "$repo" checkout -qb fixture-refused-claims "$opted_base"
edit_workflow '      - working-directory: cargo\n' \
  '      - uses: dtolnay/rust-toolchain@stable\n      - working-directory: cargo\n' \
  '      - working-directory: web\n' \
  '      - run: cat ./ops/notes.txt\n      - working-directory: web\n        run: npm ci\n      - working-directory: web\n'
printf '%s\n' 'cargo cargo/* # reason: the toolchain action picks the compiler' \
  'web web/* # reason: npm ci installs what the suite loads' >>"$repo/.github/ci-lanes.conf"
mkdir -p "$repo/ops"
printf 'notes\n' >"$repo/ops/notes.txt"
git -C "$repo" add -A
git -C "$repo" commit -qm 'refused Rust and Vitest jobs with reasoned claims'
refused_claims_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-refused-shared "$refused_claims_base"
# Both refused lanes claim one settings file, and the Rust lane also claims a
# file the proved shell lane reads.
printf '%s\n' 'cargo context.sh ops/toolchain.env # reason: the toolchain action reads the shared settings' \
  'web ops/toolchain.env # reason: npm ci reads the toolchain settings' >>"$repo/.github/ci-lanes.conf"
printf 'toolchain\n' >"$repo/ops/toolchain.env"
git -C "$repo" add -A
git -C "$repo" commit -qm 'refused lanes claim a shared settings file and a shell input'
refused_shared_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-refused-unclaimed "$refused_claims_base"
# The refused Vitest job reads nothing before its refusal, so only the
# missing claim can select it.
edit_workflow '      - run: cat ./ops/notes.txt\n' ''
edit_file "$repo/.github/ci-lanes.conf" 'web web/* # reason: npm ci installs what the suite loads\n' ''
git -C "$repo" commit -qam 'the refused Vitest job has no claim'
refused_unclaimed_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-checkout-path "$refused_claims_base"
# The CI template's layout: the job runs in the directory its checkout creates.
edit_workflow '      - uses: dtolnay/rust-toolchain@stable\n      - working-directory: cargo\n' \
  '      - uses: actions/checkout@v7\n        with:\n          path: subject\n      - working-directory: subject\n'
git -C "$repo" commit -qam 'a refused job runs in the directory its checkout creates'
checkout_path_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-refused-executable "$refused_claims_base"
# The claimed shell job runs a script whose interpreter the reader refuses.
edit_workflow '        run: bash ../shared.sh\n' '        run: bash ../shared.sh\n      - run: ./tools/run.py\n'
printf '#!/usr/bin/env python3\nprint("run")\n' >"$repo/tools/run.py"
chmod +x "$repo/tools/run.py"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a claimed shell job runs a Python script'
refused_executable_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-linked-workdir "$refused_claims_base"
# The claimed Cargo job runs in its crates through a tracked link.
ln -s cargo "$repo/crates"
edit_workflow '      - working-directory: cargo\n' '      - working-directory: crates\n'
edit_file "$repo/.github/ci-lanes.conf" 'cargo cargo/* ' 'cargo rust-toolchain.toml '
git -C "$repo" add -A
git -C "$repo" commit -qm 'a claimed Cargo job runs in a linked directory'
linked_workdir_base="$(git -C "$repo" rev-parse HEAD)"
# The Cargo and Vitest readers each read their job, then a shape refusal
# follows: the toolchain action, and an imported module that can load a Node
# builtin. The shell job tests for a file a change can add to a package
# tree Cargo scans.
git -C "$repo" checkout -qb fixture-refused-scope "$opted_base"
edit_workflow '      - working-directory: cargo\n' \
  '      - uses: dtolnay/rust-toolchain@stable\n      - working-directory: cargo\n'
printf '%s\n' 'export const shared = process.getBuiltinModule("node:fs").existsSync("../tools/input.sh") ? 42 : 0' >"$repo/shared.mjs"
printf '%s\n' 'test -e ./cargo/primary/notes.txt' >>"$repo/tools/check.sh"
printf '{"lockfileVersion":3}\n' >"$repo/web/package-lock.json"
printf '%s\n' 'cargo rust-toolchain.toml # reason: the toolchain action picks the compiler' \
  'web web/fixtures/* # reason: the suite reads its fixtures at runtime' >>"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'claimed Cargo and Vitest jobs refused after their readers ran'
refused_scope_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-refused-config "$refused_scope_base"
# Vite reads a TypeScript config under the root, which the Vitest reader
# refuses before its walk.
printf '{}\n' >"$repo/web/tsconfig.json"
git -C "$repo" add -A
git -C "$repo" commit -qm 'the refused Vitest root holds a TypeScript config'
refused_config_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-refused-import-package "$refused_scope_base"
# The Vitest reader resolves a TypeScript module outside its root, then
# refuses the next import in the same file before the walk reaches that module.
mkdir -p "$repo/lib"
printf '%s\n' '{"type":"module"}' >"$repo/lib/package.json"
printf '%s\n' 'export const lib: number = 42' >"$repo/lib/lib.ts"
cat >"$repo/web/check.test.mjs" <<'JS'
import { expect, test } from 'vitest'
import { lib } from '../lib/lib.ts'
import { other } from 'other'
test('module', () => expect(lib + other).toBe(84))
JS
git -C "$repo" add -A
git -C "$repo" commit -qm 'the refused Vitest job imports a module beside its own package file'
refused_import_package_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-refused-runner "$refused_scope_base"
# The claimed shell job dispatches a lane through a runner whose interpreter
# the reader refuses.
edit_workflow '        run: bash ../shared.sh\n' '        run: bash ../shared.sh\n      - run: bin/run --lane check\n'
mkdir -p "$repo/bin"
printf '#!/usr/bin/env python3\nprint("check")\n' >"$repo/bin/run"
chmod +x "$repo/bin/run"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a claimed shell job runs a Python lane runner'
refused_runner_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-cargo-registry "$opted_base"
printf 'itoa = "1"\n' >>"$repo/cargo/bridge/Cargo.toml"
git -C "$repo" commit -qam 'a scanned package has a registry dependency'
cargo_registry_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-cargo-rustdoc-env "$opted_base"
# Cargo selects its doctest executable through RUSTDOC. The classifier must
# retain the lane for this change without executing the workflow or its tool.
# https://doc.rust-lang.org/cargo/reference/environment-variables.html#environment-variables-cargo-reads
edit_workflow '      lanes: ${{ steps.classify.outputs.lanes }}\n' \
  '      lanes: ${{ steps.classify.outputs.lanes }}\n      rustdoc: ${{ steps.doc-tool.outputs.path }}\n' \
  '  shell:\n' '      - id: doc-tool\n        run: echo "path=./primary/doc-tool" >> "$GITHUB_OUTPUT"\n  shell:\n' \
  '      - working-directory: cargo\n        run: cargo test -p primary\n' \
  '      - working-directory: cargo\n        env:\n          RUSTDOC: ${{ needs.changes.outputs.rustdoc }}\n        run: cargo test -p primary\n'
printf '%s\n' '#!/bin/sh' 'exit 0' >"$repo/cargo/primary/doc-tool"
chmod +x "$repo/cargo/primary/doc-tool"
git -C "$repo" add -A
git -C "$repo" commit -qm 'an expression selects a Rustdoc executable outside the Cargo sources'

git -C "$repo" checkout -qb fixture-cargo-metadata-env fixture-cargo-rustdoc-env
edit_workflow '          RUSTDOC: ' '          CHANGED_PATHS: '
git -C "$repo" commit -qam 'the same job output is metadata under CHANGED_PATHS'

git -C "$repo" checkout -qb fixture-cargo-suite "$opted_base"
# An integration suite outside Cargo's target directories, which a tests link
# can expose.
mkdir -p "$repo/cargo/primary/suite"
printf '#[test]\nfn linked() {}\n' >"$repo/cargo/primary/suite/linked.rs"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a package holds a suite outside its target directories'
cargo_suite_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-cargo-link "$opted_base"
mv "$repo/cargo/primary/src" "$repo/cargo/primary/impl_a"
mkdir -p "$repo/cargo/primary/impl_b" "$repo/cargo/primary/suite"
printf '#[test]\nfn linked() {}\n' >"$repo/cargo/primary/impl_b/lib.rs"
printf 'Integration tests live here.\n' >"$repo/cargo/primary/suite/README.md"
ln -s impl_a "$repo/cargo/primary/src"
ln -s suite "$repo/cargo/primary/tests"
[ -L "$repo/cargo/primary/src" ]
[ -L "$repo/cargo/primary/tests" ]
git -C "$repo" add -A
git -C "$repo" commit -qm 'Cargo follows links to its implicit library and integration suite'
cargo_link_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-cargo-explicit-link "$cargo_link_base"
ln -s ../primary/impl_a "$repo/cargo/spare/chosen"
[ -L "$repo/cargo/spare/chosen" ]
printf '\n[lib]\npath = "../spare/chosen/lib.rs"\n' >>"$repo/cargo/primary/Cargo.toml"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a selected Cargo target follows a link in an unselected package'
# Either lookup location can widen discovery beyond the claimed web fixtures.
for config_fixture in vitest-root-config vitest-local-config; do
  git -C "$repo" checkout -qb "fixture-$config_fixture" "$refused_scope_base"
  config_path=vitest.config.mjs
  [ "$config_fixture" != vitest-local-config ] || config_path="web/$config_path"
  printf '%s\n' "export default { test: { dir: '..', include: ['**/*.test.mjs'] } }" >"$repo/$config_path"
  git -C "$repo" add -A
  git -C "$repo" commit -qm 'a Vitest config widens discovery past the root'
done
git -C "$repo" checkout -qb fixture-vitest-import-link "$static_base"
mkdir -p "$repo/lib"
printf 'export const shared = 42\n' >"$repo/lib/impl_a.mjs"
printf 'export const shared = 43\n' >"$repo/lib/impl_b.mjs"
ln -s impl_a.mjs "$repo/lib/linked.mjs"
[ -L "$repo/lib/linked.mjs" ]
edit_file "$repo/web/check.test.mjs" "'../shared.mjs'" "'../lib/linked.mjs'"
printf '%s\n' 'web web/fixtures/* # reason: the suite reads its fixtures at runtime' >>"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a claimed Vitest lane imports a link outside its root'
for import_fixture in after-link extensionless parent-hop; do
  git -C "$repo" checkout -qb "fixture-vitest-import-link-$import_fixture" fixture-vitest-import-link
  case "$import_fixture" in
    after-link)
      ln -s impl_a.mjs "$repo/lib/first.mjs"
      [ -L "$repo/lib/first.mjs" ]
      edit_file "$repo/web/check.test.mjs" "import { shared } from '../lib/linked.mjs'" \
        "import '../lib/first.mjs'\nimport { shared } from '../lib/linked.mjs'" ;;
    extensionless) edit_file "$repo/web/check.test.mjs" '../lib/linked.mjs' '../lib/linked' ;;
    parent-hop)
      mkdir -p "$repo/outside/nested"
      printf 'nested\n' >"$repo/outside/nested/README"
      ln -s ../outside/nested "$repo/lib/hop"
      [ -L "$repo/lib/hop" ]
      edit_file "$repo/web/check.test.mjs" '../lib/linked.mjs' '../lib/hop/../linked.mjs' ;;
  esac
  git -C "$repo" add -A
  git -C "$repo" commit -qm "Vitest reaches the link through $import_fixture resolution"
done
git -C "$repo" checkout -qb fixture-vitest-refused-import "$static_base"
# The Vitest reader refuses an import it has resolved, and no shell lane reads it.
printf '%s\n' 'cat ./tools/outer.sh' 'source ./tools/outer.sh' >"$repo/tools/check.sh"
printf '%s\n' 'export const shared = process.getBuiltinModule("node:fs").existsSync("../tools/input.sh") ? 42 : 0' >"$repo/shared.mjs"
printf '%s\n' 'web web/fixtures/* # reason: the suite reads its fixtures at runtime' >>"$repo/.github/ci-lanes.conf"
git -C "$repo" commit -qam 'a claimed Vitest suite imports a module that can load a Node builtin'
vitest_refused_import_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-claimed-cargo "$opted_base"
printf '%s\n' 'cargo cargo/* # reason: the toolchain file picks the compiler' >>"$repo/.github/ci-lanes.conf"
git -C "$repo" commit -qam 'a Cargo lane the reader can read keeps a reasoned claim'
claimed_cargo_base="$(git -C "$repo" rev-parse HEAD)"
# The shell lane claims one changed path while Cargo's reader leaves another
# changed path unresolved, so the claim must not reach the unresolved one.
git -C "$repo" checkout -qb fixture-claim-beside-unread "$opted_base"
printf '%s\n' 'shell cargo/spare/notes.txt # reason: the external runner reads the notes' >>"$repo/.github/ci-lanes.conf"
printf 'notes\n' >"$repo/cargo/spare/notes.txt"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a shell claim beside a Cargo read the reader leaves unresolved'
claim_beside_unread_base="$(git -C "$repo" rev-parse HEAD)"
# A claimed Vitest lane whose read the change itself leaves unproved: a
# changed package path beside an import no package owns, or a changed name
# git quotes in the private index.
git -C "$repo" checkout -qb fixture-vitest-change-caused "$static_base"
printf '%s\n' 'web web/fixtures/* # reason: the suite reads its fixtures at runtime' >>"$repo/.github/ci-lanes.conf"
mkdir -p "$repo/.agents/skills/loose"
printf '%s\n' 'export const helper = 42' >"$repo/.agents/skills/loose/helper.mjs"
printf '%s\n' 'export const slash = 42' >"$repo/web/back\\slash.mjs"
cat >"$repo/web/check.test.mjs" <<'JS'
import { expect, test } from 'vitest'
import { helper } from '../.agents/skills/loose/helper.mjs'
test('unowned package module', () => expect(helper).toBe(42))
JS
git -C "$repo" add -A
git -C "$repo" commit -qm 'a claimed Vitest lane imports a module no package owns'
vitest_change_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-cargo-child "$opted_base"
cat >"$repo/cargo/primary/src/lib.rs" <<'RS'
// let path = "/etc/hosts";
#[path = "../../spare/src/mod.rs"]
mod external;

#[test]
fn checks_child() {
    assert_eq!(external::child::value(), 42);
}
RS
printf 'pub mod child;\n' >"$repo/cargo/spare/src/mod.rs"
printf 'pub fn value() -> u8 { 42 }\n' >"$repo/cargo/spare/src/child.rs"
# The Cargo reader's literal-path scan meets the commented path first, which
# the shared resolver refuses as a shape cause. The claim names no child of
# the out-of-package module, so only the reader turning that refusal into one
# that leaves the job unread keeps the lane.
printf '%s\n' 'cargo rust-toolchain.toml # reason: the toolchain file picks the compiler' \
  >>"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'Cargo compiles a child of an out-of-package module'
cargo_child_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-cargo-linked-child "$opted_base"
mkdir -p "$repo/cargo/primary/linked"
cat >"$repo/cargo/primary/src/lib.rs" <<'RS'
#[cfg(test)]
#[path = "../linked/mod.rs"]
mod linked;

#[test]
fn checks_linked_child() {
    assert_eq!(linked::child::value().trim(), "42");
}
RS
printf 'pub mod child;\n' >"$repo/cargo/primary/linked/mod.rs"
cat >"$repo/cargo/primary/linked/child.rs" <<'RS'
pub fn value() -> &'static str {
    include_str!("../../spare/src/input.txt")
}
RS
printf '42\n' >"$repo/cargo/spare/src/input.txt"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a linked child reads an input outside its target source tree'
cargo_linked_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-cargo-parent-hop "$opted_base"
mkdir -p "$repo/cargo/spare/cache"
printf 'only\n' >"$repo/cargo/spare/cache/only.txt"
for input in cargo/spare/hop.txt cargo/spare/input.txt cargo/bridge/hop.txt; do
  printf '42\n' >"$repo/$input"
done
cat >"$repo/cargo/primary/src/lib.rs" <<'RS'
#[test]
fn reads_through_directories() {
    assert_eq!(include_str!("../../spare/cache/../hop.txt").trim(), "42");
    assert_eq!(include_str!("../../bridge/src/../hop.txt").trim(), "42");
    assert_eq!(bridge::INPUT.trim(), "42");
}
RS
printf '%s\n' 'pub fn value() -> u8 { 42 }' \
  'pub const INPUT: &str = include_str!("../../spare/input.txt");' >"$repo/cargo/bridge/src/lib.rs"
printf '%s\n' 'cat ./cargo/spare/input.txt' >>"$repo/tools/check.sh"
git -C "$repo" add -A
git -C "$repo" commit -qm 'Rust includes pass through a member directory and a dependency source tree'
cargo_parent_hop_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-queue-prerequisite "$static_base"
write_workflow queue-prerequisite >"$repo/.github/workflows/ci.yml"
printf '%s\n' 'shell:queue shared.mjs # reason: the queue also checks the shared module' \
  >"$repo/.github/ci-lanes.conf"
printf 'HARNESS_CI_QUEUE_PATHS = ""\n' >>"$repo/kendex.settings.toml"
queue_reader=.agents/skills/harness-ci/scripts/lib/ci-lanes.sh
mkdir -p "$repo/${queue_reader%/*}"
cp "$HARNESS_CI_PACKAGE/scripts/lib/ci-lanes.sh" "$repo/$queue_reader"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a selected lane needs a queue-marked reader of a shared input'
queue_prereq_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-shared-runtime "$static_base"
cat >"$repo/web/check.test.mjs" <<'JS'
import { expect, test, vi } from 'vitest'
test('runtime input shared by shell', async () => {
  const loaded = await vi.importActual('../shared.mjs')
  expect(loaded.shared).toBe(42)
})
JS
git -C "$repo" commit -qam 'load the shell input through the Vitest runtime'
shared_runtime_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-runtime-only "$static_base"
write_workflow web-only >"$repo/.github/workflows/ci.yml"
git -C "$repo" rm -q -- .github/ci-lanes.conf
printf '%s\n' 'export const value = 42' >"$repo/runtime-only.mjs"
cat >"$repo/web/check.test.mjs" <<'JS'
import { expect, test, vi as loader } from 'vitest'
test('runtime input in a one-lane workflow', async () => {
  const loaded = await loader.importActual('../runtime-only.mjs')
  expect(loaded.value).toBe(42)
})
JS
git -C "$repo" add -A
git -C "$repo" commit -qm 'one Vitest lane reads a runtime-only module'
runtime_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-computed "$runtime_base"
printf '%s\n' 'export const value = 0' >"$repo/web/shared.mjs"
printf '%s\n' 'export const value = 42' >"$repo/web/shared.mjs-runtime.mjs"
cat >"$repo/web/check.test.mjs" <<'JS'
import { expect, test } from 'vitest'
test('computed module path in a one-lane workflow', async () => {
  const suffix = '-runtime.mjs'
  const loaded = await import('./shared.mjs' + suffix)
  expect(loaded.value).toBe(42)
})
JS
git -C "$repo" add -A
git -C "$repo" commit -qm 'one Vitest lane reads a computed module path'
computed_base="$(git -C "$repo" rev-parse HEAD)"
# vg main 478029ef uses extends: true inline projects, a root @ alias and
# inherited setupFiles. Keep the inputs literal and the suites disjoint here.
git -C "$repo" checkout -qb fixture-vitest-literal "$runtime_base"
mkdir -p "$repo/web/app/nested" "$repo/web/src"
git -C "$repo" rm -q -- web/check.test.mjs
cat >"$repo/web/vitest.config.ts" <<'TS'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  resolve: { alias: { '@': '/src' } },
  test: {
    environment: 'node',
    setupFiles: ['./src/test-setup.ts'],
    projects: [
      { extends: true, test: { name: 'unit', include: ['app/**/*.test.ts'] } },
      { extends: true, test: { name: 'build', include: ['src/**/*.build.test.ts'] } },
    ],
  },
})
TS
printf '%s\n' '{"compilerOptions":{"paths":{"@/*":["./web/src/*"]}}}' >"$repo/tsconfig.json"
printf 'export const value = 42\n' >"$repo/web/src/aliased.ts"
printf 'export const value = 42\n' >"$repo/web/src/setup-helper.ts"
cat >"$repo/web/src/test-setup.ts" <<'TS'
import { value } from './setup-helper.ts'
if (value !== 42) throw Error('unexpected setup value')
TS
cat >"$repo/web/app/nested/check.test.ts" <<'TS'
import { expect, test } from 'vitest'
import { value } from '@/aliased'
test('aliased module', () => expect(value).toBe(42))
TS
cat >"$repo/web/src/check.build.test.ts" <<'TS'
import { expect, test } from 'vitest'
test('build project', () => expect(true).toBe(true))
TS
git -C "$repo" add -A
git -C "$repo" commit -qm 'literal Vitest projects inherit the setup and alias'
vitest_literal_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-vitest-ts-paths "$vitest_literal_base"
edit_file "$repo/web/vitest.config.ts" "alias: { '@': '/src' }" 'tsconfigPaths: true'
edit_file "$repo/tsconfig.json" './web/src/*' './lib/*'
mkdir -p "$repo/lib"
git -C "$repo" mv web/src/aliased.ts lib/aliased.ts
git -C "$repo" commit -qam 'Vite resolves the same alias from TypeScript paths'
git -C "$repo" checkout -qb fixture-vitest-scratch-path
printf 'export {}\n' >"$repo/lib/stable.ts"
edit_file "$repo/web/app/nested/check.test.ts" "import { value } from '@/aliased'" \
  "import '@/stable'\nimport { value } from '@/aliased'"
printf '%s\n' 'web web/fixtures/* # reason: fixtures are read at runtime' >"$repo/.github/ci-lanes.conf"
git -C "$repo" add -A
git -C "$repo" commit -qm 'Vitest claims fixtures separately from its alias imports'
git -C "$repo" checkout -qb fixture-vitest-alias-link fixture-vitest-scratch-path
git -C "$repo" mv lib/aliased.ts lib/impl_a.ts
printf 'export const value = 43\n' >"$repo/lib/impl_b.ts"
ln -s impl_a.ts "$repo/lib/aliased.ts"
[ -L "$repo/lib/aliased.ts" ]
git -C "$repo" add -A
git -C "$repo" commit -qm 'Vite finds a link when appending the TypeScript extension to an alias'
git -C "$repo" checkout -qb fixture-vitest-setup-suffix fixture-vitest-ts-paths
printf 'export const value = 42\n' >"$repo/lib/aliased.js.ts"
edit_file "$repo/web/src/test-setup.ts" "'./setup-helper.ts'" "'@/aliased.js'"
edit_file "$repo/web/app/nested/check.test.ts" "import { value } from '@/aliased'" 'const value = 42'
git -C "$repo" add -A
git -C "$repo" commit -qm 'setup reads the TypeScript substitute ahead of an appended extension'
git -C "$repo" checkout -qb fixture-vitest-pruned-alias "$vitest_literal_base"
git -C "$repo" mv web/src/aliased.ts web/src/node_modules-info.ts
edit_file "$repo/web/app/nested/check.test.ts" "'@/aliased'" "'@/node_modules-info'"
git -C "$repo" commit -qam 'Vitest prunes a tracked alias input from its changed graph'
git -C "$repo" checkout -qb fixture-vitest-comment-boundary "$vitest_literal_base"
edit_file "$repo/web/vitest.config.ts" 'import { defineConfig }' '/* First comment */\nconst marker = 1\n/* Second comment */\nimport { defineConfig }'
git -C "$repo" commit -qam 'an ordinary declaration between comments is outside the literal grammar'
git -C "$repo" checkout -qb fixture-vitest-computed-config "$vitest_literal_base"
edit_file "$repo/web/vitest.config.ts" '    ],\n' '    ].slice(),\n'
git -C "$repo" commit -qam 'Vitest computes its projects'

while IFS='|' read -r label source; do
  git -C "$repo" checkout -qb "fixture-$label" "$vitest_literal_base"
  printf '%s\n' "$source" >>"$repo/web/app/nested/check.test.ts"
  git -C "$repo" commit -qam "$label"
done <<'ROWS'
vitest-process|const platform = process.platform
vitest-fetch|const fetchFixture = () => fetch('https://example.com/')
vitest-import-meta|const moduleUrl = import.meta.url
vitest-node-builtin|import { basename } from 'node:path'; const filename = basename('/src/input.ts')
vitest-file-url|const fixture = new URL('../../../shared.mjs', import.meta.url)
ROWS
git -C "$repo" checkout -qb fixture-shell "$opted_base"
printf '%s\n' 'input=./shared.mjs' 'cat "$input"' >"$repo/tools/check.sh"
git -C "$repo" commit -qam 'shell command with a computed input'
shell_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-import "$opted_base"
cat >"$repo/web/opaque.test.mjs" <<'JS'
import { basename } from /* Node built-in */ 'path'
import { expect, test } from 'vitest'
test('base name', () => expect(basename('/root/item')).toBe('item'))
JS
git -C "$repo" add -A
git -C "$repo" commit -qm 'Vitest command with a commented nonlocal import'
import_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-config "$opted_base"
printf '{"compilerOptions":{"experimentalDecorators":true}}\n' >"$repo/tsconfig.json"
printf '%s\n' 'cat ./tsconfig.json' >"$repo/tools/check.sh"
cat >"$repo/web/check.test.mjs" <<'JS'
import { expect, test } from 'vitest'
test('module', () => expect(42).toBe(42))
JS
printf 'export const value = 42\n' >"$repo/web/bridge.mjs"
cat >"$repo/web/decorators.test.ts" <<'TS'
import { expect, test } from 'vitest'
function tag(_target: unknown, _name: string, _index: number) {}
class Subject {
  value(@tag input: number) { return input }
}
test('parameter decorator', () => expect(new Subject().value(42)).toBe(42))
TS
git -C "$repo" add -A
git -C "$repo" commit -qm 'Vitest inherits decorators from the root config'
config_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-indexed "$opted_base"
python3 - "$repo/.github/workflows/ci.yml" <<'PY'
from pathlib import Path
import re
import sys
path = Path(sys.argv[1])
updated, gates = re.subn(r"needs\.changes\.outputs\.lane_([a-z_]+)",
                        r"needs.changes.outputs[format('lane{0}\1', '_')]",
                        path.read_text())
assert gates > 0
path.write_text(updated)
PY
git -C "$repo" commit -qam 'equivalent lane lookups with computed output keys'
indexed_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-aliased "$opted_base"
python3 - "$repo/.github/workflows/ci.yml" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1])
source = path.read_text()
updated = source.replace("\n      lane_", "\n      gate_").replace(
    "needs.changes.outputs.lane_", "needs.changes.outputs.gate_")
assert updated != source
path.write_text(updated)
PY
git -C "$repo" commit -qam 'forward per-lane verdicts through output aliases'
aliased_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-aggregate "$opted_base"
cat >"$repo/.github/workflows/ci.yml" <<'YAML'
name: CI
on: merge_group
env:
  TEST_MODE: smoke
jobs:
  changes:
    runs-on: ubuntu-latest
    steps:
      - id: classify
        uses: vanillagreencom/kendex/.github/actions/change-class@main
  ci:
    needs: changes
    runs-on: ubuntu-latest
    steps:
      - run: true
YAML
git -C "$repo" add -A
git -C "$repo" commit -qm 'aggregate-only workflow'
aggregate_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-dispatch "$queue_base"
git -C "$repo" rm -q -- .github/ci-lanes.conf
mkdir -p "$repo/bin" "$repo/.agents/skills/math/scripts/lib"
cat >"$repo/bin/check" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
lane_table=(
  "check-scans:
    scan
  "
  "check-lane-host:
    lane-host
  "
  "check-other:
    other
  "
)
step_scan() {
  bash ./bin/check-scans.sh
}
step_lane_host() {
  ./bin/check-lane-host.sh
}
step_other() {
  bash ./bin/check-other.sh
}
case ${1-} in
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
done
SH
cat >"$repo/bin/check-lane-host.sh" <<'SH'
#!/usr/bin/env bash
source ./bin/markdown.sh
SH
chmod +x "$repo/bin/check" "$repo/bin/check-lane-host.sh"
fixture_helper=.agents/skills/math/scripts/lib/md-refs.awk
printf 'BEGIN { print 42 }\n' >"$repo/$fixture_helper"
printf 'cat ./%s\n' "$fixture_helper" >"$repo/bin/check-scans.sh"
printf 'cat ./%s\n' "$fixture_helper" >"$repo/bin/markdown.sh"
printf 'cat ./bin/other.txt\n' >"$repo/bin/check-other.sh"
printf 'unrelated input\n' >"$repo/bin/other.txt"
python3 - "$repo/.kendex-generated.json" "$fixture_helper" <<'PY'
import json
from pathlib import Path
import sys
inventory = Path(sys.argv[1])
paths = json.loads(inventory.read_text())
paths.append(sys.argv[2])
inventory.write_text(json.dumps(paths) + "\n")
PY
write_dispatch_workflow() {
  local gate="$1" shape="${2:-}" lane needs
  cat <<YAML
name: CI
on: [pull_request, merge_group]
jobs:
  changes:
    outputs:
      lanes: \${{ steps.markdown.outputs.markdown_only == 'true' && 'false' || steps.$gate.outputs.lanes }}
      markdown_only: \${{ steps.markdown.outputs.markdown_only }}
      change_class: \${{ steps.classify.outputs.change_class }}
      queue_deferred: \${{ steps.verdict.outputs.queue_deferred }}
      lane_check-scans: \${{ steps.verdict.outputs.lane_check-scans }}
      lane_check-lane-host: \${{ steps.verdict.outputs.lane_check-lane-host }}
      lane_check-other: \${{ steps.verdict.outputs.lane_check-other }}
YAML
  cat <<'YAML'
    env:
      EVENT: ${{ github.event_name }}
      BASE: ${{ github.event.pull_request.base.sha || github.event.merge_group.base_sha }}
      HEAD: ${{ github.event.pull_request.head.sha || github.event.merge_group.head_sha }}
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - id: markdown
        run: |
          markdown=false
          paths="$(git diff --name-only "$BASE" "$HEAD")"
          if [ -n "$paths" ] && ! grep -qv '\.md$' <<<"$paths"; then
            markdown=true
          fi
          echo "markdown_only=$markdown" >>"$GITHUB_OUTPUT"
      - id: classify
        uses: vanillagreencom/kendex/.github/actions/change-class@main
      - id: verdict
        env:
          QUEUE_ONLY: ${{ steps.classify.outputs.queue_only }}
          LANE_VERDICTS: ${{ steps.classify.outputs.lane_verdicts }}
YAML
  if [ "$shape" = wrong-event ]; then
    printf '%s\n' '          EVENT: pull_request'
  fi
  cat <<'YAML'
        run: |
          printf '%s\n' "$LANE_VERDICTS" >>"$GITHUB_OUTPUT"
          deferred=false
          if [ "$EVENT" = pull_request ] && [ "$QUEUE_ONLY" = true ] && grep -q '^lane_[a-z0-9_-]*=false$' <<<"$LANE_VERDICTS"; then
            deferred=true
            echo 'lane_check-scans=false' >>"$GITHUB_OUTPUT"
          fi
          echo "queue_deferred=$deferred" >>"$GITHUB_OUTPUT"
YAML
  for lane in check-scans check-other check-lane-host; do
    needs=changes
    if [ "$lane" = check-scans ] && [[ "$shape" = scan-*-prerequisite ]]; then
      needs='[changes, check-other]'
    fi
    cat <<YAML
  $lane:
    needs: $needs
YAML
    if [ "$lane" = check-scans ]; then
      cat <<'YAML'
    if: ${{ !cancelled() && (needs.changes.result != 'success' || (needs.changes.outputs.markdown_only == 'true' && github.event_name == 'merge_group') || (needs.changes.outputs.markdown_only != 'true' && ((needs.changes.outputs.change_class != 'render' && needs.changes.outputs.queue_deferred != 'true') || needs.changes.outputs.lane_check-scans != 'false'))) }}
YAML
    elif [ "$lane:$shape" = check-other:scan-independent-prerequisite ]; then
      printf '%s\n' '    if: ${{ !cancelled() }}'
    else
      cat <<YAML
    if: \${{ !cancelled() && (needs.changes.result != 'success' || (needs.changes.outputs.lanes != 'false' && needs.changes.outputs.lane_$lane != 'false')) }}
YAML
    fi
    cat <<YAML
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
YAML
    case "$lane:$shape" in
      check-lane-host:local-action)
        printf '%s\n' '      - uses: ./.github/actions/package-runtimes' ;;
      check-lane-host:opaque-host)
        printf '%s\n' '      - run: bin/check-opaque --lane check-lane-host'
        continue ;;
      check-scans:opaque-prefix)
        cat <<'YAML'
      - if: needs.changes.outputs.markdown_only == 'true'
        run: bin/check --markdown-merge
YAML
        ;;
      check-lane-host:opaque-prefix)
        cat <<'YAML'
      - run: |
          printf '%s\n' ready >/dev/null
          bin/check --lane check-lane-host
YAML
        continue ;;
    esac
    printf '      - run: bin/check --lane %s\n' "$lane"
  done
}
write_dispatch_workflow classify >"$repo/.github/workflows/ci.yml"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a runner dispatches named lanes through a derived workflow gate'
dispatch_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-unmapped "$dispatch_base"
write_dispatch_workflow absent >"$repo/.github/workflows/ci.yml"
git -C "$repo" commit -qam 'the workflow gate has no output publisher'
dispatch_unmapped_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-opaque-dispatch "$dispatch_base"
cat >"$repo/bin/check" <<'SH'
#!/usr/bin/env bash
exec bash "./bin/$2.sh"
SH
write_dispatch_workflow classify local-action >"$repo/.github/workflows/ci.yml"
git -C "$repo" commit -qam 'the runner computes the script name'
dispatch_opaque_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-scan-prerequisite "$dispatch_base"
write_dispatch_workflow classify scan-independent-prerequisite >"$repo/.github/workflows/ci.yml"
git -C "$repo" commit -qam 'the scan prerequisite runs independently of the lanes output'
dispatch_scan_prereq_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-gated-scan-prerequisite "$dispatch_scan_prereq_base"
write_dispatch_workflow classify scan-gated-prerequisite >"$repo/.github/workflows/ci.yml"
git -C "$repo" commit -qam 'the scan depends on a job gated by the lanes output'
dispatch_gated_scan_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-opaque-prefix "$dispatch_base"
write_dispatch_workflow classify opaque-prefix >"$repo/.github/workflows/ci.yml"
git -C "$repo" commit -qam 'opaque steps before literal runner calls'
dispatch_opaque_prefix_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-opaque-host "$dispatch_base"
git -C "$repo" show "$dispatch_opaque_base:bin/check" >"$repo/bin/check-opaque"
chmod +x "$repo/bin/check-opaque"
write_dispatch_workflow classify opaque-host >"$repo/.github/workflows/ci.yml"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a single opaque lane runner beside resolved peers'
dispatch_opaque_host_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-wrong-event "$dispatch_base"
write_dispatch_workflow classify wrong-event >"$repo/.github/workflows/ci.yml"
git -C "$repo" commit -qam 'a step shadows the job event with a pull request constant'
dispatch_wrong_event_base="$(git -C "$repo" rev-parse HEAD)"
# The shape of fleet's bin/check at fleet f016d9f8: marks beside fixture names
# in the lane entries, lanes with no step, a step with more than literal
# commands on a lane no job runs, and each lane's fixture files found under
# bin/fixtures/LANE/ after its steps.
git -C "$repo" checkout -qb fixture-fleet-dispatch "$dispatch_base"
write_fleet_runner() { # TMUX_GUARD_CLOSE
  cat <<'SH'
#!/bin/bash
set -euo pipefail
lane_table=(
  "check-scans:
    scan
    @always
  "
  "check-lane-host:
    lane-host-home-guard
    lane-host-accounts.sh +isolated
  "
  "check-other:
    +host
  "
  "check-tmux:
    tmux-guard
  "
)
step_scan() {
  bash ./bin/check-scans.sh
}
step_lane_host_home_guard() {
  bash ./bin/check-lane-host.sh
}
step_tmux_guard() {
  local entry word
  for entry in "${lane_table[@]}"; do
    for word in ${entry#*:}; do
      bash "./bin/${word%.sh}.sh"
SH
  printf '%s\n' "$1"
  cat <<'SH'
}
case ${1-} in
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
  fixtures=$(find "bin/fixtures/$name" -mindepth 1 -maxdepth 1 -type f \( -name '*.sh' -o -name '*.py' \) | LC_ALL=C sort)
  while IFS= read -r fixture <&3; do
    case $fixture in
      *.sh) bash "$fixture" ;;
      *.py) python3 "$fixture" ;;
    esac
  done 3<<<"$fixtures"
done
SH
}
write_fleet_runner '    done
  done' >"$repo/bin/check"
mkdir -p "$repo/bin/fixtures/check-lane-host" "$repo/bin/fixtures/check-other"
printf 'cat ./bin/host.txt\n' >"$repo/bin/fixtures/check-lane-host/lane-host-accounts.sh"
printf 'host input\n' >"$repo/bin/host.txt"
printf 'cat ./bin/other.txt\n' >"$repo/bin/fixtures/check-other/client.sh"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a runner runs each lane fixture its directory holds'
dispatch_fleet_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-fleet-python "$dispatch_fleet_base"
printf 'print("client")\n' >"$repo/bin/fixtures/check-other/client.py"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a lane runs a Python fixture'
dispatch_fleet_python_base="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -qb fixture-fleet-brace "$dispatch_fleet_base"
# The step's function ends on its last command's line, after a literal "{"
# argument, so the cat runs at the top level of every lane.
write_fleet_runner '    done
  done; echo {; }
cat ./bin/top.txt
step_after() {
  true' >"$repo/bin/check"
printf 'top input\n' >"$repo/bin/top.txt"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a step function closes before its brace line'
dispatch_fleet_brace_base="$(git -C "$repo" rev-parse HEAD)"
# A ")#" does not start a comment, so the "}" after it ends the step, and
# the "{" a later ")#" hides opens a group that closes the function's line.
git -C "$repo" checkout -qb fixture-fleet-brace-comment "$dispatch_fleet_brace_base"
write_fleet_runner '    done
  done; echo $(echo a)#b; }
cat ./bin/top.txt
: $(true)#; {
  true' >"$repo/bin/check"
git -C "$repo" commit -qam 'a step function closes after a comment-like word'
dispatch_fleet_brace_comment_base="$(git -C "$repo" rev-parse HEAD)"
# The backslash-newline joins "<<", and the quote in the heredoc's data
# pairs with the one in the later comment.
git -C "$repo" checkout -qb fixture-fleet-brace-heredoc "$dispatch_fleet_brace_base"
write_fleet_runner "    done
  done
  cat <\\
<EOF
'
EOF
  true; }
cat ./bin/top.txt
step_after() {
  true # it's" >"$repo/bin/check"
git -C "$repo" commit -qam 'a step function closes after a continued heredoc'
dispatch_fleet_brace_heredoc_base="$(git -C "$repo" rev-parse HEAD)"
# The first brace and the phantom definition belong to a construct in an
# unselected step. Bash reaches dispatch without defining step_phantom.
while IFS='|' read -r construct opening closing; do
  git -C "$repo" checkout -qb "fixture-dispatch-fleet-open-$construct" "$dispatch_fleet_base"
  if [ "$construct" = nbsp-comment ]; then
    opening=$'\xc2\xa0'"$opening"
  fi
  write_fleet_runner "    done
  done
  $opening
}
step_phantom() {
  true
$closing" | sed 's/^    lane-host-home-guard$/    phantom/' >"$repo/bin/check"
  git -C "$repo" commit -qam "a step function holds a multiline $construct construct"
done <<'ROWS'
single|: '|#'
nbsp-comment|#'|#'
double|x='"' "|#"
backtick|: `|#`
substitution|: "$(printf '%s' "|#")"
ansi-c|: $'\'|#'
ROWS
# find lists a fixture name holding a newline as two lines, so the runner
# runs ./run.sh, a file no fixture names.
git -C "$repo" checkout -qb fixture-fleet-newline "$dispatch_fleet_base"
printf 'true\n' >"$repo/bin/fixtures/check-other/x"$'\n'"run.sh"
printf 'echo split\n' >"$repo/run.sh"
git -C "$repo" add -A
git -C "$repo" commit -qm 'a fixture name holds a newline'
dispatch_fleet_newline_base="$(git -C "$repo" rev-parse HEAD)"
# The host lane also reads a path on the shipped queue list, whose
# queue_only answer reads inputs=run, and claims another such path.
git -C "$repo" checkout -qb fixture-fleet-queue "$dispatch_fleet_base"
printf '[env]\nHARNESS_CI_PER_PUSH_REASON = "per-lane queue marks"\n' >"$repo/kendex.settings.toml"
printf '%s\n' 'check-lane-host:queue bin/fixtures/check-lane-host/* skills/review-gate/standard.json # reason: the queue proves the host lane' \
  >"$repo/.github/ci-lanes.conf"
mkdir -p "$repo/skills/review-gate/scripts"
printf 'queue input\n' >"$repo/skills/review-gate/scripts/x.txt"
printf '{}\n' >"$repo/skills/review-gate/standard.json"
printf 'cat ./skills/review-gate/scripts/x.txt\n' >>"$repo/bin/fixtures/check-lane-host/lane-host-accounts.sh"
mkdir -p "$repo/.agents/skills/harness-ci/scripts/lib"
cp "$HARNESS_CI_PACKAGE/scripts/lib/ci-lanes.sh" "$repo/.agents/skills/harness-ci/scripts/lib/ci-lanes.sh"
git -C "$repo" add -A
git -C "$repo" commit -qm 'the host lane takes the merge queue'
dispatch_fleet_queue_base="$(git -C "$repo" rev-parse HEAD)"
git clone --quiet "$repo" "$trusted"
real_git="$(type -P git)"
mkdir -p "$SANDBOX/claims-unread"
cat >"$SANDBOX/claims-unread/git" <<'SH'
#!/usr/bin/env bash
case "${1:-}:${3:-}:${4:-}:${5:-}" in
  -C:cat-file:blob:*:.github/ci-lanes.conf) exit 42 ;;
esac
exec "$SCANNER_TEST_GIT" "$@"
SH
chmod +x "$SANDBOX/claims-unread/git"
for ownership_file in .kendex-generated.json .kendex-lock.json; do
  mkdir -p "$SANDBOX/ownership-read/$ownership_file"
  cat >"$SANDBOX/ownership-read/$ownership_file/git" <<'SH'
#!/usr/bin/env bash
directory=${0%/*}
if [ "${1:-}" = cat-file ] && [ "${2:-}" = blob ]; then
  case "${3:-}" in *:"${directory##*/}") exit 42 ;; esac
fi
exec "$SCANNER_TEST_GIT" "$@"
SH
  chmod +x "$SANDBOX/ownership-read/$ownership_file/git"
done
if [ -x "$root/ui/node_modules/.bin/vitest" ]; then
  modules="$root/ui/node_modules"
else
  # Resolve the real tool in the runner cache, outside all fixture checkouts.
  binary="$(npm exec --yes --package=vitest@4.1.11 -- which vitest)"
  modules="$(cd "$(dirname "$binary")/.." && pwd -P)"
fi
ln -s "$modules" "$trusted/web/node_modules"
ln -s "$modules" "$repo/web/node_modules"

# The verifier supplies the established render proof. Lane selection still
# reads the committed inventory and lock through the ordinary classifier.
cat >"$SANDBOX/bin/kendex" <<'VERIFY'
#!/usr/bin/env bash
case "$*" in
  --version) printf 'kendex 0.0.0-stub\n' ;;
  'verify --help') printf '%s\n' '  --bot-instructions-from <DIR>' ;;
  *)
    skill=.codex/skills/math
    [ ! -d .github/skills/math ] || skill=.github/skills/math
    extra= math_extra= checked=2
    if [ -f .codex/agents/auditor.toml ]; then
      extra=',{"kind":"agent","name":"auditor","state":"ok","positions":[{"path":".codex/agents/auditor.toml","owns":"file"},{"path":".github/agents/auditor.agent.md","owns":"file"}]}'
      math_extra=',{"path":".agents/skills/math","owns":"tree"}'
      checked=3
    fi
    printf '{"version":1,"clean":true,"checked":%s,"failed":0,"base_owned":[{"path":"%s","owns":"tree"}],"rows":[{"kind":"skill","name":"math","state":"ok","positions":[{"path":"%s","owns":"tree"}%s]},{"kind":"inventory","state":"ok","positions":[{"path":".kendex-generated.json","owns":"file"}]}%s]}\n' "$checked" "$skill" "$skill" "$math_extra" "$extra"
    ;;
esac
VERIFY
chmod +x "$SANDBOX/bin/kendex"
mkdir -p "$SANDBOX/failing-cargo"
printf '#!/usr/bin/env bash\nexit 1\n' >"$SANDBOX/failing-cargo/cargo"
chmod +x "$SANDBOX/failing-cargo/cargo"

verdict() { sed -n "/^lane_$1=/s/^lane_$1=//p" "$2"; }

# Run the fixture's output steps and evaluate its actual job conditions with
# the same GitHub expression reader as ci-template.test.sh.
dispatch_workflow_jobs() { # REPO CLASSIFIER_OUTPUT BASE HEAD EVENT JOB...
  python3 - "$@" "$TEST_DIR/lib/gh-eval.py" "$SANDBOX" <<'PY'
import json
import os
from pathlib import Path
import subprocess
import sys
import yaml

repo, classified, base, head, event, *selected_jobs, evaluator, sandbox = sys.argv[1:]
jobs = yaml.load((Path(repo) / ".github/workflows/ci.yml").read_text(), Loader=yaml.BaseLoader)["jobs"]
control = jobs["changes"]
github = {"event_name": event, "event": {"merge_group": {"base_sha": base, "head_sha": head}}}

def read_outputs(path):
    rows = iter(Path(path).read_text().splitlines())
    values = {}
    for row in rows:
        if "<<" in row:
            key, marker = row.split("<<", 1)
            lines = []
            while (line := next(rows)) != marker:
                lines.append(line)
            values[key] = "\n".join(lines)
        elif row:
            key, value = row.split("=", 1)
            values[key] = value
    return values

def expression(text):
    return text.removeprefix("${{").removesuffix("}}").strip()

def evaluate(text, context):
    return json.loads(subprocess.check_output(
        [sys.executable, evaluator, "value", json.dumps(context), expression(text)],
    ))

steps = {"classify": {"outputs": read_outputs(classified)}}
job_env = {name: evaluate(value, {"github": github}) for name, value in control.get("env", {}).items()}
for step in control["steps"]:
    if step.get("id") not in {"markdown", "verdict", "lanes", "declaration"}:
        continue
    step_env = {name: evaluate(value, {"steps": steps}) for name, value in step.get("env", {}).items()}
    output = Path(sandbox) / "dispatch-step-output"
    output.write_text("")
    subprocess.run(["bash", "-ec", step["run"]], cwd=repo, check=True,
                   env={**os.environ, **job_env, **step_env, "GITHUB_OUTPUT": str(output)})
    steps[step["id"]] = {"outputs": read_outputs(output)}

outputs = {name: evaluate(value, {"steps": steps}) for name, value in control["outputs"].items()}
results = {"changes": {"result": "success", "outputs": outputs}}
eligible = []
for name in selected_jobs:
    job = jobs[name]
    needs = job["needs"] if isinstance(job["needs"], list) else [job["needs"]]
    context = {"github": github, "needs": {need: results[need] for need in needs}}
    condition = f"{name}\t{','.join(needs)}\t{expression(job['if'])}\n"
    runs = subprocess.check_output([sys.executable, evaluator, "jobs", json.dumps(context)],
                                   input=condition, text=True).strip()
    results[name] = {"result": "success" if runs else "skipped"}
    if runs:
        eligible.append(name)
print(",".join(eligible))
PY
}

rows=0
while IFS='|' read -r label path shell cargo web installed event expected_gate scans host other dispatch_cause dispatch_lanes ungated; do
  [ -z "${LANE_REACH_CASE:-}" ] || [ "$label" = "$LANE_REACH_CASE" ] || continue
  rows=$((rows + 1))
  base="$opted_base"
  push_ref=refs/heads/main
  case "$label" in
    source|removed-source|shared-gate|shell-workdir|vitest-import|vitest-unread|vitest-external|installed|installed-push|shared-root-config|vitest-ancestor-config)
      base="$static_base" ;;
    vitest-package-sibling) base="$vitest_package_base" ;;
    vitest-copilot-sibling) base="$vitest_copilot_base" ;;
    vitest-disabled-sibling) base="$vitest_disabled_base" ;;
    vitest-unowned-disabled) base="$vitest_unowned_base" ;;
    vitest-alias-link) base="$(git -C "$repo" rev-parse fixture-vitest-alias-link)" ;;
    vitest-alias-*|vitest-setup-import) base="$vitest_literal_base" ;;
    vitest-ts-paths-shadow) base="$(git -C "$repo" rev-parse fixture-vitest-ts-paths)" ;;
    vitest-step-env*) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    vitest-ts-paths|vitest-computed-config|vitest-process|vitest-fetch|vitest-import-meta|vitest-node-builtin|vitest-file-url|\
    vitest-setup-suffix|vitest-pruned-alias|vitest-comment-boundary|vitest-scratch-path)
      base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    agent-pair) base="$agent_pair_base" ;;
    command-pair) base="$command_pair_base" ;;
    shell-parent-hop) base="$parent_hop_base" ;;
    workflow-env|workflow-env-sourced|workflow-env-config|workflow-env-claimed) base="$workflow_env_base" ;;
    workflow-env-step-claimed) base="$(git -C "$repo" rev-parse fixture-workflow-env-step)" ;;
    workflow-env-*|workflow-defaults|event-gate*) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    vg-gates) base="$vg_gates_base" ;;
    scanner-direct|scanner-prefix|scanner-tail|scanner-installer-input|scanner-*-unread|scanner-*-unread-installer)
      base="$scanner_base" ;;
    scanner-setup-cache-off-hit|scanner-setup-probe-added)
      base="$(git -C "$repo" rev-parse fixture-scanner-setup-cache-off)" ;;
    scanner-setup-probe-removed) base="$(git -C "$repo" rev-parse fixture-scanner-setup-probe-yarn-modern)" ;;
    scanner-*) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    shared-runtime) base="$shared_runtime_base" ;;
    shell-symlink) base="$symlink_base" ;;
    refused-claim-shared|refused-claim-read) base="$refused_shared_base" ;;
    refused-claim-*|refused-proved-read|refused-ordinary-read) base="$refused_claims_base" ;;
    refused-unclaimed) base="$refused_unclaimed_base" ;;
    refused-shell-only|refused-vitest-package|refused-build-script|refused-added-target|refused-added-test)
      base="$refused_scope_base" ;;
    refused-vitest-config) base="$refused_config_base" ;;
    refused-import-package|refused-import-tsconfig) base="$refused_import_package_base" ;;
    refused-runner) base="$refused_runner_base" ;;
    cargo-registry-dependency) base="$cargo_registry_base" ;;
    cargo-rustdoc-env|cargo-metadata-env|npm-install-step-env) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    cargo-tests-link) base="$cargo_suite_base" ;;
    cargo-src-link|cargo-first-test-through-link) base="$cargo_link_base" ;;
    cargo-explicit-link|vitest-root-config|vitest-local-config|vitest-import-link*)
      base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    refused-executable) base="$refused_executable_base" ;;
    linked-workdir-*) base="$linked_workdir_base" ;;
    vitest-refused-import) base="$vitest_refused_import_base" ;;
    checkout-path|restored-workdir|symlink-workdir) base="$checkout_path_base" ;;
    cargo-tool-failure) base="$claimed_cargo_base" ;;
    claim-beside-unread) base="$claim_beside_unread_base" ;;
    vitest-owner-unresolved|vitest-changed-unread) base="$vitest_change_base" ;;
    deleted-workdir) base="$deleted_workdir_base" ;;
    cargo-external-child) base="$cargo_child_base" ;;
    cargo-linked-child) base="$cargo_linked_base" ;;
    cargo-parent-hop|cargo-passed-dependency) base="$cargo_parent_hop_base" ;;
    queue-prerequisite) base="$queue_prereq_base" ;;
    runtime-only) base="$runtime_base" ;;
    computed-import) base="$computed_base" ;;
    aggregate-render) base="$aggregate_base" ;;
    indexed-render) base="$indexed_base" ;;
    aliased-render) base="$aliased_base" ;;
    shell-unresolved) base="$shell_base" ;;
    vitest-unresolved-import) base="$import_base" ;;
    vitest-inherited|push-unresolved) base="$config_base" ;;
    dispatch-helper|dispatch-host-source|dispatch-unrelated) base="$dispatch_base" ;;
    dispatch-unmapped) base="$dispatch_unmapped_base" ;;
    dispatch-unresolved) base="$dispatch_opaque_base" ;;
    dispatch-scan-prerequisite|dispatch-scan-readme) base="$dispatch_scan_prereq_base" ;;
    dispatch-scan-gated) base="$dispatch_gated_scan_base" ;;
    dispatch-opaque-prefix) base="$dispatch_opaque_prefix_base" ;;
    dispatch-opaque-host) base="$dispatch_opaque_host_base" ;;
    dispatch-wrong-event) base="$dispatch_wrong_event_base" ;;
    dispatch-fleet-python) base="$dispatch_fleet_python_base" ;;
    dispatch-fleet-brace) base="$dispatch_fleet_brace_base" ;;
    dispatch-fleet-brace-comment) base="$dispatch_fleet_brace_comment_base" ;;
    dispatch-fleet-brace-heredoc) base="$dispatch_fleet_brace_heredoc_base" ;;
    dispatch-fleet-open-*) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    dispatch-fleet-newline) base="$dispatch_fleet_newline_base" ;;
    dispatch-fleet-queue-*) base="$dispatch_fleet_queue_base" ;;
    dispatch-fleet-*) base="$dispatch_fleet_base" ;;
    queued-render-push) base="$queue_base" ;;
    pnpm-talk-*) base="$pnpm_base" ;;
    pnpm-ancestor-*) base="$pnpm_ancestor_base" ;;
    pnpm-setup-*) base="$pnpm_setup_base" ;;
    pnpm-variant-*) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    pnpm-proof-*|pnpm-command-*) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    web-site-proved-*) base="$(git -C "$repo" rev-parse fixture-web-site-proved)" ;;
    web-site-render-*) base="$(git -C "$repo" rev-parse fixture-web-site-render-gate)" ;;
    web-site-upstream|web-site-setup-*|npm-fresh-*) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    runner-render-shell|runner-render-no-claim|runner-render-fresh-condition|\
    runner-render-temp-undeclared|runner-render-temp-unsupported|runner-render-temp-tail)
      base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    runner-render-temp-fresh-*) base="$(git -C "$repo" rev-parse fixture-runner-render-temp-fresh)" ;;
    runner-render-shape-*)
      base="$(git -C "$repo" rev-parse fixture-runner-render-shape)" ;;
    runner-render-*) base="$(git -C "$repo" rev-parse fixture-runner-render)" ;;
    literal-matrix-read) base="$(git -C "$repo" rev-parse fixture-literal-matrix)" ;;
    literal-runner-fallback-read) base="$(git -C "$repo" rev-parse fixture-literal-runner-fallback-no-matrix)" ;;
    literal-step-read) base="$(git -C "$repo" rev-parse fixture-literal-step)" ;;
    literal-job-env-read) base="$(git -C "$repo" rev-parse fixture-literal-job-env)" ;;
    npm-run-claimed-prefix-*) base="$npm_claimed_prefix_base" ;;
    npm-run-claimed-tail-*) base="$npm_claimed_tail_base" ;;
    npm-run-claimed-incomplete|npm-install-script-incomplete) base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    npm-run-claimed-*) base="$npm_claimed_base" ;;
    npm-run-*) base="$npm_run_base" ;;
    npm-install-script-*) base="$npm_install_script_base" ;;
    literal-*|npm-config-claim|npm-context-*|npm-*lifecycle|npm-legacy-lock|npm-*-bin|npm-computed-*|npm-selected-install*|\
    npm-preload|npm-prefixed-install|npm-global-option|npm-unsupported-invocation|npm-script-retained|vercel-*)
      base="$(git -C "$repo" rev-parse "fixture-$label")" ;;
    npm-*|vercel-*) base="$npm_base" ;;
    feature-render-push) push_ref=refs/heads/feature ;;
  esac
  event="${event:-merge_group}"
  git -C "$trusted" checkout -q --detach "$base"
  git -C "$repo" checkout -q -B row "$base"
  case "$label" in
    removed-source|deleted-workdir|shell-parent-hop|cargo-parent-hop) git -C "$repo" rm -q -- "$path" ;;
    npm-context-removed) git -C "$repo" rm -qr -- "$path" ;;
    # The shell lane reads the second file, which Cargo reads only through the dependency.
    cargo-passed-dependency) printf '\n' >>"$repo/$path"; printf '\n' >>"$repo/cargo/spare/input.txt" ;;
    checkout-attributes|nested-attributes) printf '*.sh eol=crlf\n' >"$repo/$path" ;;
    vitest-import) printf 'export const value = 43\n' >"$repo/$path" ;;
    vitest-external|shared-runtime) printf 'export const shared = 43\n' >"$repo/$path" ;;
    runtime-only|computed-import|vitest-alias-read|vitest-setup-import|vitest-ts-paths*|vitest-setup-suffix|\
    vitest-pruned-alias|vitest-scratch-path)
      printf 'export const value = 43\n' >"$repo/$path" ;;
    shell-symlink) printf 'physical\n' >"$repo/$path" ;;
    dispatch-helper) printf 'BEGIN { print 43 }\n' >"$repo/$path" ;;
    cargo-external-child) printf 'pub fn value() -> u8 { 43 }\n' >"$repo/$path" ;;
    cargo-linked-child) printf '43\n' >"$repo/$path" ;;
    restored-workdir) mkdir -p "$repo/${path%/*}"; printf 'restored\n' >"$repo/$path" ;;
    refused-added-target|cargo-added-target) mkdir -p "$repo/${path%/*}"; printf '\n' >"$repo/$path" ;;
    symlink-workdir) ln -s cargo "$repo/$path" ;;
    cargo-tests-link) ln -s suite "$repo/$path" ;;
    cargo-src-link) ln -sfn impl_b "$repo/$path"; [ -L "$repo/$path" ] ;;
    cargo-explicit-link) ln -sfn ../primary/impl_b "$repo/$path"; [ -L "$repo/$path" ] ;;
    vitest-import-link*) ln -sfn impl_b.mjs "$repo/$path"; [ -L "$repo/$path" ] ;;
    vitest-alias-link) ln -sfn impl_b.ts "$repo/$path"; [ -L "$repo/$path" ] ;;
    cargo-first-test-through-link) printf '#[test]\nfn linked() {}\n' >"$repo/$path" ;;
    vitest-root-config|vitest-local-config) mkdir -p "$repo/${path%/*}"; printf '\n' >"$repo/$path" ;;
    linked-workdir-swap)
      git -C "$repo" rm -q -- "$path"; mkdir "$repo/$path"; printf 'restored\n' >"$repo/$path/restored.txt" ;;
    shared-root-config) printf '{"private":true}\n' >"$repo/$path" ;;
    scanner-setup-cache-after) printf 'cache=/tmp/fixture-cache-changed\n' >"$repo/$path" ;;
    scanner-setup-probe-added) printf '%s\n' 'yarnPath: ./web/bridge.mjs' >"$repo/$path" ;;
    scanner-setup-probe-removed) git -C "$repo" rm -q -- "$path" ;;
    vitest-inherited|push-unresolved)
      printf '{"compilerOptions":{"experimentalDecorators":false}}\n' >"$repo/$path" ;;
    # A row's PATH field can name several paths, split at blanks.
    *)
      read -ra row_paths <<<"$path"
      for one in "${row_paths[@]}"; do printf '\n' >>"$repo/$one"; done ;;
  esac
  git -C "$repo" add -A
  git -C "$repo" commit -qm "$label"
  case "$label" in
  vitest-inherited|shared-runtime|runtime-only|computed-import|vitest-alias-read|vitest-setup-import|vitest-ts-paths*|\
  vitest-setup-suffix|vitest-pruned-alias|vitest-scratch-path|vitest-import-link*|vitest-alias-link)
    [ -x "$trusted/web/node_modules/.bin/vitest" ] && [ -x "$repo/web/node_modules/.bin/vitest" ]
    base_status=0 head_status=0
    (cd "$trusted/web" && ./node_modules/.bin/vitest run) >"$SANDBOX/base-vitest-log" 2>&1 || base_status=$?
    (cd "$repo/web" && ./node_modules/.bin/vitest run) >"$SANDBOX/head-vitest-log" 2>&1 || head_status=$?
    [ "$base_status" = 0 ] || cat "$SANDBOX/base-vitest-log" >&2
    [ "$head_status" = 1 ] || cat "$SANDBOX/head-vitest-log" >&2
    assert_eq "$label passes actual Vitest at base" 0 "$base_status"
    assert_eq "$label fails actual Vitest after the change" 1 "$head_status" ;;
  vitest-root-config|vitest-local-config)
    assert_eq "$label actual Vitest lists the test outside its root" ../lib/new.test.mjs \
      "$(cd "$repo/web" && ./node_modules/.bin/vitest list --filesOnly --json |
        python3 -c 'import json, os, sys; print(*sorted(os.path.relpath(row["file"]) for row in json.load(sys.stdin)
          if "lib/" in row["file"]))')" ;;
  shell-symlink)
    assert_eq "$label follows the link before its parent component" physical \
      "$(cd "$repo" && bash ./tools/check.sh)" ;;
  deleted-workdir)
    base_status=0 head_status=0
    (cd "$trusted/check-cwd") 2>/dev/null || base_status=$?
    (cd "$repo/check-cwd") 2>/dev/null || head_status=$?
    assert_eq "$label can enter the base directory" 0 "$base_status"
    assert_eq "$label cannot enter the changed directory" 1 "$head_status" ;;
  symlink-workdir)
    head_status=0
    (cd "$repo/$path") 2>/dev/null || head_status=$?
    assert_eq "$label can enter the linked directory" 0 "$head_status" ;;
  shell-parent-hop)
    base_status=0 head_status=0
    (cd "$trusted" && bash ./tools/check.sh) >/dev/null 2>&1 || base_status=$?
    (cd "$repo" && bash ./tools/check.sh) >/dev/null 2>&1 || head_status=$?
    assert_eq "$label reads its input through the base directory" 0 "$base_status"
    assert_eq "$label cannot pass through the removed directory" 1 "$head_status" ;;
  dispatch-helper)
    for member in check-scans check-lane-host; do
      assert_eq "$label $member reads the helper at runtime" "$(cat "$repo/$fixture_helper")" \
        "$(cd "$repo" && bin/check --lane "$member")"
    done ;;
  dispatch-fleet-fixture)
    assert_eq "$label lane host runs its step, then its fixture" \
      "$(cat "$repo/$fixture_helper" "$repo/bin/host.txt")" "$(cd "$repo" && bin/check --lane check-lane-host)" ;;
  dispatch-fleet-brace*)
    assert_eq "$label lane other reads the top-level input at runtime" \
      "$(cat "$repo/bin/top.txt" "$repo/bin/other.txt")" "$(cd "$repo" && bin/check --lane check-other)" ;;
  dispatch-fleet-open-*)
    status=0
    (cd "$repo" && bash bin/check --lane check-lane-host) >/dev/null 2>&1 || status=$?
    assert_eq "$label Bash dispatch reaches an undefined step" 127 "$status" ;;
  dispatch-fleet-newline)
    assert_eq "$label lane other runs the split name's second line" \
      "$(cat "$repo/bin/other.txt")"$'\n'split "$(cd "$repo" && bin/check --lane check-other)" ;;
  cargo-src-link|cargo-first-test-through-link|cargo-explicit-link)
    for checkout in "$trusted" "$repo"; do
      expected=''
      [ "$checkout" != "$repo" ] || expected='linked: test'
      # Each row checks out different sources at the same paths, including symlinks.
      listed="$(cd "$checkout/cargo" && CARGO_TARGET_DIR="$SANDBOX/$label-${checkout##*/}-cargo-target" \
        cargo test --offline --locked -p primary -- --list | sed -n '/^linked: test$/p')"
      assert_eq "$label actual Cargo lists the linked test at head" "$expected" "$listed"
    done ;;
  cargo-external-child|cargo-linked-child|cargo-parent-hop)
    base_status=0 head_status=0
    (cd "$trusted/cargo" && CARGO_TARGET_DIR="$SANDBOX/base-cargo-target" cargo test --offline --locked -p primary) \
      >"$SANDBOX/base-cargo-log" 2>&1 || base_status=$?
    (cd "$repo/cargo" && CARGO_TARGET_DIR="$SANDBOX/head-cargo-target" cargo test --offline --locked -p primary) \
      >"$SANDBOX/head-cargo-log" 2>&1 || head_status=$?
    [ "$base_status" = 0 ] || cat "$SANDBOX/base-cargo-log" >&2
    [ "$head_status" = 101 ] || cat "$SANDBOX/head-cargo-log" >&2
    assert_eq "$label passes actual Cargo at base" 0 "$base_status"
    assert_eq "$label fails actual Cargo after the change" 101 "$head_status" ;;
  esac
  if [ "$label" = vitest-pruned-alias ]; then
    assert_eq "$label actual Vitest changed listing omits the dependency" 0 \
      "$(cd "$repo/web" && ./node_modules/.bin/vitest list --filesOnly --json --changed "$base" |
        python3 -c 'import json, sys; print(len(json.load(sys.stdin)))')"
  fi
  : >"$SANDBOX/action"
  : >"$SANDBOX/local"
  tools="$SANDBOX/bin"
  # Cargo fails on this run, which says nothing of the job's shape.
  [ "$label" != cargo-tool-failure ] || tools="$SANDBOX/failing-cargo:$tools"
  case "$label" in
    scanner-inventory-unread*) tools="$SANDBOX/ownership-read/.kendex-generated.json:$tools" ;;
    scanner-lock-unread*) tools="$SANDBOX/ownership-read/.kendex-lock.json:$tools" ;;
    runner-render-unread-claim) tools="$SANDBOX/claims-unread:$tools" ;;
  esac
  head="$(git -C "$repo" rev-parse HEAD)"
  cli="$CHANGE_CLASS"
  case "$label" in
    dispatch-*) cli="${CHANGE_CLASS_UNDER_TEST:-$root/.agents/skills/harness-ci/scripts/change-class}" ;;
  esac
  # The action and the local CLI hand change_class_lanes the same evidence,
  # so a reader shape reads the same through either. What differs is the
  # route to it: the workflow named by GITHUB_WORKFLOW_REF or found by
  # discovery, GITHUB_JOB, and the class and docs records each one gathers.
  # The local CLI runs on the rows that vary those inputs: each event, the
  # render, trivial and queue-only classes, both queue-only inputs= marks,
  # declared text, a roster the reader refuses, and the installed CLI's
  # dispatch route. Each classifier run is most of a row's time.
  implementations=(action)
  case "$label" in
    source|queue-prerequisite|installed|installed-push|queued-render-push|feature-render-push|\
    runner-render-*|web-site-proved-docs|dispatch-helper|dispatch-scan-readme|dispatch-unmapped|\
    dispatch-fleet-queue-derived|dispatch-fleet-queue-unproved)
      implementations=(action local) ;;
  esac
  printf '{"ref":"%s","before":"%s","after":"%s","forced":false,"repository":{"default_branch":"main"}}\n' \
    "$push_ref" "$base" "$head" >"$SANDBOX/event"
  PATH="$tools:$PATH" SCANNER_TEST_GIT="$real_git" CLASSIFIER="$classifier" EVENT="$event" BASE="$base" HEAD="$head" GITHUB_SHA="$head" \
    GITHUB_REPOSITORY=example/lane-reach GITHUB_JOB=changes GITHUB_REF="$push_ref" \
    GITHUB_WORKFLOW_REF="example/lane-reach/.github/workflows/ci.yml@$push_ref" GITHUB_EVENT_PATH="$SANDBOX/event" \
    QUEUE_ONLY_DEFAULT=true \
    REPO="$repo" LANES_FROM="$trusted" GITHUB_OUTPUT="$SANDBOX/action" "$action" \
    >"$SANDBOX/stdout" 2>"$SANDBOX/action-log" || { cat "$SANDBOX/action-log"; exit 1; }
  if [ "${#implementations[@]}" -gt 1 ]; then
    (
      unset GITHUB_REPOSITORY GITHUB_JOB GITHUB_WORKFLOW_REF
      PATH="$tools:$PATH" SCANNER_TEST_GIT="$real_git" GITHUB_REF="$push_ref" GITHUB_SHA="$head" GITHUB_EVENT_PATH="$SANDBOX/event" \
        "$cli" --event "$event" --base "$base" --head "$head" --queue-only-default true \
        --repo "$repo" --lanes-from "$trusted" --output "$SANDBOX/local"
    ) \
      >"$SANDBOX/stdout" 2>"$SANDBOX/local-log" || { cat "$SANDBOX/local-log"; exit 1; }
  fi
  for lane in shell cargo web installed; do
    actual="$(verdict "$lane" "$SANDBOX/action")"
    if [ "$actual" != "${!lane}" ]; then cat "$SANDBOX/action-log" >&2; fi
    assert_eq "$label $lane" "${!lane}" "$actual"
    [ "${#implementations[@]}" -eq 1 ] ||
      assert_eq "$label $lane local parity" "$actual" "$(verdict "$lane" "$SANDBOX/local")"
  done
  case "$label" in
    web-site-*)
      case "$label" in
        web-site-proved-docs|web-site-setup-env) expected_jobs=build ;;
        web-site-proved-code) expected_jobs=guards,lint-typecheck,test ;;
        web-site-render-docs) expected_jobs=guards ;;
        web-site-render-code) expected_jobs=lint-typecheck,test,build ;;
        web-site-upstream|web-site-setup-*) expected_jobs=guards,lint-typecheck,test,build ;;
      esac
      for implementation in "${implementations[@]}"; do
        output="$SANDBOX/$implementation"
        eligible=""
        for lane in guards lint-typecheck test build; do
          actual="$(verdict "$lane" "$output")"
          case "$actual" in
            true|false) valid_verdict=true ;;
            *) valid_verdict="" ;;
          esac
          assert_eq "$label $implementation has a verdict for $lane" true "$valid_verdict"
          [ "$actual" != true ] || eligible="$eligible,$lane"
        done
        assert_eq "$label $implementation selects lanes" "$expected_jobs" "${eligible#,}"
        assert_eq "$label $implementation reaches the derived reader" derived-reach \
          "$(sed -n 's/^lanes_cause=//p' "$output")"
        case "$label" in
          web-site-render-*|web-site-setup-env)
            assert_eq "$label $implementation derives every job" '' \
              "$(sed -n '/^lane-reach: .*cause=/p' "$SANDBOX/$implementation-log")" ;;
        esac
      done ;;
    dispatch-*)
      for implementation in "${implementations[@]}"; do
        output="$SANDBOX/$implementation"
        log="$SANDBOX/$implementation-log"
        actual="$(verdict check-lane-host "$output")"
        if [ "$actual" != "$host" ]; then cat "$log" >&2; fi
        assert_eq "$label $implementation scans" "$scans" "$(verdict check-scans "$output")"
        assert_eq "$label $implementation lane host" "$host" "$actual"
        assert_eq "$label $implementation other" "$other" "$(verdict check-other "$output")"
        assert_eq "$label $implementation gate" "${dispatch_lanes:-true}" "$(sed -n 's/^lanes=//p' "$output")"
        assert_eq "$label $implementation roster cause" "$dispatch_cause" \
          "$(sed -n 's/^lanes_cause=//p' "$output")"
        case "$label" in
          dispatch-scan-readme)
            assert_eq "$label $implementation class" trivial "$(sed -n 's/^change_class=//p' "$output")"
            assert_eq "$label $implementation scan and prerequisite run" 'check-other,check-scans' \
              "$(dispatch_workflow_jobs "$repo" "$output" "$base" "$head" "$event" \
                check-other check-scans check-lane-host)" ;;
          dispatch-scan-prerequisite)
            assert_eq "$label $implementation ordinary eligible jobs" 'check-other,check-scans,check-lane-host' \
              "$(dispatch_workflow_jobs "$repo" "$output" "$base" "$head" "$event" \
                check-other check-scans check-lane-host)" ;;
          dispatch-scan-gated)
            assert_eq "$label $implementation rejected prerequisite" 'unsupported-scan-prerequisite job=check-other' \
              "$(sed -n 's/^lane-reach: cause=//p' "$log")" ;;
          dispatch-unmapped)
            assert_eq "$label $implementation diagnostic" unmapped-lanes-output \
              "$(sed -n 's/^lane-reach: cause=//p' "$log")" ;;
          dispatch-wrong-event)
            assert_eq "$label $implementation diagnostic" unsupported-lanes-emitter \
              "$(sed -n 's/^lane-reach: cause=//p' "$log")" ;;
          dispatch-unresolved|dispatch-opaque-host)
            runner=bin/check
            if [ "$label" = dispatch-opaque-host ]; then runner=bin/check-opaque; fi
            assert_eq "$label $implementation diagnostic" \
              "job=check-lane-host cause=unresolved-lane-dispatch command=$runner --lane check-lane-host" \
              "$(sed -n 's/^lane-reach: \(job=check-lane-host cause=unresolved-lane-dispatch command=.*\) reason=.*/\1/p' "$log")" ;;
          dispatch-fleet-python|dispatch-fleet-brace*|dispatch-fleet-newline)
            case "$label" in
              dispatch-fleet-python) reason='runner-fixture-opaque fixture=bin/fixtures/check-other/client.py' ;;
              dispatch-fleet-brace*) reason='runner-function-boundary-unproved function=step_tmux_guard' ;;
              *) reason='runner-fixture-name-newline folder=bin/fixtures/check-other' ;;
            esac
            assert_eq "$label $implementation diagnostic" \
              "cause=unresolved-lane-dispatch command=bin/check --lane check-other reason=$reason" \
              "$(sed -n 's/^lane-reach: job=check-other //p' "$log")" ;;
          dispatch-fleet-open-*)
            assert_eq "$label $implementation diagnostic" \
              'cause=unresolved-lane-dispatch command=bin/check --lane check-lane-host reason=runner-function-boundary-unproved function=step_tmux_guard' \
              "$(sed -n 's/^lane-reach: job=check-lane-host //p' "$log")" ;;
          dispatch-fleet-queue-*)
            cause=queue-deferred
            [ "$label" != dispatch-fleet-queue-unproved ] || cause=queue-cause-unproved
            assert_eq "$label $implementation host cause" "$cause" \
              "$(sed -n 's/^lane: name=check-lane-host verdict=[a-z]* cause=\([a-z-]*\) .*/\1/p' "$log")" ;;
          dispatch-opaque-prefix)
            assert_eq "$label $implementation conditional step diagnostic" \
              'job=check-scans cause=opaque-step-condition command=bin/check --lane check-scans' \
              "$(sed -n 's/^lane-reach: \(job=check-scans cause=opaque-step-condition.*\)/\1/p' "$log")"
            assert_eq "$label $implementation unsupported setup diagnostic" \
              'job=check-lane-host cause=computed-command command=bin/check --lane check-lane-host' \
              "$(sed -n 's/^lane-reach: \(job=check-lane-host cause=computed-command.*\)/\1/p' "$log")" ;;
        esac
      done ;;
    vg-gates)
      for implementation in "${implementations[@]}"; do
        output="$SANDBOX/$implementation"
        for lane in guards test; do
          assert_eq "$label $implementation no input reaches $lane" false "$(verdict "$lane" "$output")"
        done
      done
      assert_eq "$label non-render merge group runs guards alone" guards \
        "$(dispatch_workflow_jobs "$repo" "$SANDBOX/action" "$base" "$head" "$event" guards test)" ;;
    scanner-*)
      case "$label" in
        scanner-direct|scanner-commented|scanner-setup-cache-off|scanner-setup-cache-false)
          scanner_verdict=false; scanner_cause='' ;;
        scanner-prefix|scanner-tail|scanner-setup-cache-off-hit) scanner_verdict=true; scanner_cause='' ;;
        scanner-installer-input) scanner_verdict=true; scanner_cause='opaque-gitleaks-path reason=changed-installer-input' ;;
        scanner-cached) scanner_verdict=true; scanner_cause='opaque-gitleaks-cache-restore' ;;
        scanner-no-contract) scanner_verdict=true; scanner_cause='opaque-gitleaks-path reason=installer-contract' ;;
        scanner-indirect|scanner-wrong-owner) scanner_verdict=true; scanner_cause='opaque-gitleaks-path reason=installer-ownership' ;;
        scanner-attributes) scanner_verdict=true; scanner_cause='opaque-gitleaks-path reason=installer-attributes' ;;
        scanner-wrong-path|scanner-extra-command|scanner-comment-expression)
          scanner_verdict=true; scanner_cause='opaque-runner' ;;
        scanner-implicit-shell|scanner-step-env)
          scanner_verdict=true; scanner_cause='opaque-gitleaks-path reason=step-context' ;;
        scanner-opaque-prefix) scanner_verdict=true; scanner_cause='opaque-gitleaks-path reason=unproved-prefix' ;;
        scanner-setup-cache|scanner-setup-cache-after|scanner-setup-cache-pnpm)
          scanner_verdict=true; scanner_cause='opaque-gitleaks-path reason=cache-capable-setup' ;;
        scanner-setup-probe-npm)
          scanner_verdict=true; scanner_cause='opaque-node-setup reason=package-manager-config path=.npmrc' ;;
        scanner-setup-probe-yarn-classic)
          scanner_verdict=true; scanner_cause='opaque-node-setup reason=package-manager-config path=.yarnrc' ;;
        scanner-setup-probe-yarn-modern|scanner-setup-probe-added|scanner-setup-probe-removed)
          scanner_verdict=true; scanner_cause='opaque-node-setup reason=package-manager-config path=.yarnrc.yml' ;;
        scanner-setup-probe-yarn-env)
          scanner_verdict=true; scanner_cause='opaque-node-setup reason=package-manager-env key=YARN_CONFIG' ;;
        scanner-inventory-unread*)
          scanner_verdict=true; scanner_cause='opaque-ownership-read operation=read-blob path=.kendex-generated.json reason=git-exit-42' ;;
        scanner-lock-unread*)
          scanner_verdict=true; scanner_cause='opaque-ownership-read operation=read-blob path=.kendex-lock.json reason=git-exit-42' ;;
      esac
      scanner_cause_pattern='^lane-reach: job=test cause='
      case "$label" in scanner-*-unread-installer) scanner_cause_pattern='^lane-reach: cause=' ;; esac
      for implementation in "${implementations[@]}"; do
        assert_eq "$label $implementation scanner verdict" "$scanner_verdict" \
          "$(verdict test "$SANDBOX/$implementation")"
        assert_eq "$label $implementation scanner refusal" "$scanner_cause" \
          "$(sed -n "s/$scanner_cause_pattern//p" "$SANDBOX/$implementation-log")"
        if [ "$label" = scanner-prefix ] || [ "$label" = scanner-tail ]; then
          assert_eq "$label $implementation literal input read" hit \
            "$(sed -n 's/^lane: name=test verdict=true .* evidence=\([a-z]*\)$/\1/p' "$SANDBOX/$implementation-log")"
        fi
      done ;;
  esac
  if [ -n "$ungated" ]; then
    for implementation in "${implementations[@]}"; do
      assert_eq "$label $implementation ungated lane" "$ungated" \
        "$(verdict orphan "$SANDBOX/$implementation")"
    done
  fi
  refusal=""
  case "$label" in
    workflow-env-expression|workflow-env-absolute|workflow-env-option) refusal=opaque-workflow-env ;;
    workflow-env-bash-env-absolute)
      refusal='opaque-workflow-env key=BASH_ENV path=/home/runner/work/R/R/tools/env.sh' ;;
    workflow-env-bash-env-blank) refusal="opaque-workflow-env key=BASH_ENV path='./tools/env ci.sh'" ;;
    workflow-defaults) refusal=opaque-workflow-defaults ;;
    event-gate-unguarded) refusal=unsupported-lane-gate ;;
  esac
  if [ -n "$refusal" ]; then
    for implementation in "${implementations[@]}"; do
      assert_eq "$label $implementation diagnostic" "$refusal" \
        "$(sed -n 's/^lane-reach: cause=//p' "$SANDBOX/$implementation-log")"
    done
  fi
  refused_jobs=""
  case "$label" in
    cargo-external-child) refused_jobs='job=cargo cause=computed-path' ;;
    cargo-registry-dependency) refused_jobs='job=cargo cause=cargo-external-dependency' ;;
    cargo-rustdoc-env) refused_jobs='job=cargo cause=opaque-step-env' ;;
    refused-shell-only|refused-vitest-package|refused-build-script|refused-added-target|refused-added-test)
      refused_jobs='job=cargo cause=opaque-action,job=web cause=vitest-opaque-source' ;;
    refused-vitest-config) refused_jobs='job=cargo cause=opaque-action,job=web cause=vitest-opaque-config' ;;
    refused-import-package|refused-import-tsconfig)
      refused_jobs='job=cargo cause=opaque-action,job=web cause=vitest-opaque-import' ;;
    refused-runner)
      refused_jobs='job=cargo cause=opaque-action,job=shell cause=unresolved-lane-dispatch,job=web cause=vitest-opaque-source' ;;
    refused-executable)
      refused_jobs='job=cargo cause=opaque-action,job=shell cause=unsupported-script-interpreter,job=web cause=opaque-npm-lock' ;;
    refused-*) refused_jobs='job=cargo cause=opaque-action,job=web cause=opaque-npm-lock' ;;
    checkout-path|restored-workdir|symlink-workdir|linked-workdir-swap)
      refused_jobs='job=cargo cause=working-directory-unproved,job=web cause=opaque-npm-lock' ;;
    linked-workdir-target|linked-workdir-miss) refused_jobs='job=cargo cause=indirect-path,job=web cause=opaque-npm-lock' ;;
    vitest-refused-import) refused_jobs='job=web cause=vitest-opaque-source' ;;
    vitest-file-url) refused_jobs='job=web cause=vitest-opaque-source' ;;
    vitest-computed-config|vitest-comment-boundary) refused_jobs='job=web cause=vitest-opaque-config' ;;
    vitest-setup-suffix) refused_jobs='job=web cause=vitest-module-unresolved' ;;
    vitest-pruned-alias) refused_jobs='job=web cause=vitest-import-outside-changed-graph' ;;
    computed-import) refused_jobs='job=web cause=vitest-runtime-import' ;;
    vitest-root-config|vitest-local-config) refused_jobs='job=cargo cause=opaque-action,job=web cause=vitest-loaded-config' ;;
    cargo-tool-failure) refused_jobs='job=cargo cause=cargo-exit-1' ;;
    vitest-owner-unresolved) refused_jobs='job=web cause=vitest-import-owner-unresolved' ;;
    vitest-changed-unread) refused_jobs='job=web cause=vitest-changed-paths-unread' ;;
    pnpm-talk-*|pnpm-ancestor-*|pnpm-variant-pnpm) refused_jobs='job=web cause=pnpm-config-unread' ;;
    pnpm-variant-input|pnpm-variant-volta|pnpm-variant-newline) refused_jobs='job=web cause=opaque-action' ;;
    pnpm-proof-invalid-pin|pnpm-proof-action-install) refused_jobs='job=web cause=opaque-action' ;;
    pnpm-proof-mixed-runner|pnpm-proof-mixed-runner-continued) refused_jobs='job=web cause=opaque-shell-command' ;;
    pnpm-proof-mixed-runner-opaque-prefix) refused_jobs='job=web cause=opaque-step' ;;
    pnpm-proof-npm-ci-prefix) refused_jobs='job=web cause=opaque-pnpm-prefix' ;;
    pnpm-command-*) refused_jobs='job=web cause=computed-command' ;;
    pnpm-proof-needs-build|pnpm-proof-implicit-reinstall|pnpm-proof-hook|pnpm-proof-local|pnpm-proof-lifecycle|\
    pnpm-proof-workspace-link|pnpm-proof-workspace-glob|pnpm-proof-runner|pnpm-proof-*-conflict|\
    pnpm-proof-manager-old|pnpm-proof-manager-missing|pnpm-proof-*-allowlist|pnpm-proof-boot-config|\
    pnpm-proof-boot-mismatch|pnpm-proof-peer-unresolved)
      refused_jobs='job=web cause=pnpm-config-unread' ;;
    web-site-upstream)
      refused_jobs='job=build cause=pnpm-config-unread,job=guards cause=opaque-step-env,job=lint-typecheck cause=pnpm-config-unread,job=test cause=pnpm-config-unread' ;;
    web-site-setup-undeclared|web-site-setup-other-runner|web-site-setup-quoted-runner|web-site-setup-unrelated-runner)
      refused_jobs='job=lint-typecheck cause=opaque-runner' ;;
    npm-fresh-undeclared) refused_jobs='job=web cause=opaque-runner' ;;
    web-site-setup-unset-version)
      refused_jobs='job=build cause=opaque-action,job=lint-typecheck cause=opaque-action,job=test cause=opaque-action' ;;
    web-site-setup-step-env|web-site-setup-job-env) refused_jobs='job=lint-typecheck cause=opaque-action' ;;
    literal-matrix-computed) refused_jobs='job=web cause=opaque-matrix' ;;
    literal-runner-os|literal-runner-arch|literal-runner-shell|literal-runner-label|literal-runner-computed)
      refused_jobs='job=web cause=opaque-runner' ;;
    runner-render-miss|runner-render-read|runner-render-claim|runner-render-shell|runner-render-no-claim|\
    runner-render-temp-undeclared|runner-render-temp-unsupported)
      refused_jobs='job=web cause=opaque-runner' ;;
    runner-render-temp-fresh-*|runner-render-temp-tail) refused_jobs='job=web cause=computed-command' ;;
    runner-render-fresh-condition) refused_jobs='job=web cause=opaque-step-condition' ;;
    runner-render-shape-*) refused_jobs='job=web cause=opaque-action' ;;
    literal-runner-cache-restore) refused_jobs='job=web cause=opaque-action' ;;
    literal-runner-cache-install) refused_jobs='job=web cause=opaque-gitleaks-cache-restore' ;;
    literal-runner-cache-derived-path) refused_jobs='job=web cause=opaque-runner' ;;
    literal-runner-script-args) refused_jobs='job=web cause=opaque-shell-command' ;;
    literal-runner-script-read) refused_jobs='job=web cause=computed-command' ;;
    literal-runner-script-early) refused_jobs='job=web cause=opaque-step' ;;
    literal-runner-fixed-after-pnpm) refused_jobs='job=web cause=pnpm-config-unread' ;;
    literal-step-if-computed) refused_jobs='job=web cause=opaque-step-condition' ;;
    literal-step-env-computed) refused_jobs='job=web cause=opaque-step-env' ;;
    vitest-step-env-*) refused_jobs='job=web cause=opaque-step-env' ;;
    literal-job-env-computed) refused_jobs='job=web cause=opaque-job-env' ;;
    literal-job-path) refused_jobs='job=web cause=opaque-job-env' ;;
    npm-run-claimed-*|npm-install-script-incomplete) refused_jobs='job=web cause=opaque-npm-job' ;;
    npm-computed-directory) refused_jobs='job=web cause=computed-path' ;;
    npm-selected-install-claim) refused_jobs='job=web cause=opaque-shell-command' ;;
    npm-script-retained|npm-project-lifecycle|npm-installed-bin|npm-context-same-step|npm-context-checkout-path)
      refused_jobs='job=web cause=opaque-npm-prefix' ;;
    npm-context-removed) refused_jobs='job=web cause=working-directory-unproved' ;;
    npm-context-compound) refused_jobs='job=web cause=computed-command' ;;
    npm-legacy-lock) refused_jobs='job=web cause=opaque-npm-lock' ;;
    npm-*-bin) refused_jobs='job=web cause=opaque-npm-bin' ;;
    npm-computed-script) refused_jobs='job=web cause=opaque-npm-script' ;;
    npm-unsupported-invocation) refused_jobs='job=web cause=opaque-shell-command' ;;
    npm-config-claim) refused_jobs='job=web cause=opaque-npm-config' ;;
    npm-lifecycle|npm-linked-lifecycle) refused_jobs='job=web cause=opaque-npm-dependency' ;;
    npm-preload) refused_jobs='job=web cause=opaque-step-env' ;;
    npm-prefixed-install|npm-global-option) refused_jobs='job=web cause=opaque-npm-options' ;;
    npm-ref-mismatch) refused_jobs='job=web cause=opaque-checkout-ref' ;;
    vercel-*) refused_jobs='job=web cause=opaque-vercel-command' ;;
  esac
  if [ -n "$refused_jobs" ]; then
    # Each row holds only while the reader refuses these jobs for these causes.
    for implementation in "${implementations[@]}"; do
      assert_eq "$label $implementation refused jobs" "$refused_jobs" \
        "$(sed -n 's/^lane-reach: \(job=[a-z0-9_-]* cause=[a-z0-9-]*\).*/\1/p' "$SANDBOX/$implementation-log" | sort | paste -sd, -)"
    done
  fi
  npm_prefix_detail=''
  case "$label" in
    npm-script-retained) npm_prefix_detail='step=4 reason=opaque-shell-command' ;;
    npm-project-lifecycle) npm_prefix_detail='step=3 reason=opaque-shell-command' ;;
    npm-installed-bin) npm_prefix_detail='step=3 path=npm-project reason=opaque-npm-installed-bin' ;;
    npm-context-same-step) npm_prefix_detail='step=3 reason=opaque-shell-command' ;;
    npm-context-checkout-path) npm_prefix_detail='step=1 reason=opaque-action action=actions/checkout@v7' ;;
  esac
  if [ -n "$npm_prefix_detail" ]; then
    for implementation in "${implementations[@]}"; do
      assert_eq "$label $implementation prefix refusal" "$npm_prefix_detail" \
        "$(sed -n 's/^lane-reach: job=web cause=opaque-npm-prefix //p' "$SANDBOX/$implementation-log")"
    done
  fi
  env_refusal=""
  case "$label" in
    workflow-env-unreadable) env_refusal='key=BASH_ENV path=tools/env.sh reason=computed-command' ;;
    workflow-env-preload) env_refusal='key=NODE_OPTIONS path=tools/setup.cjs reason=unsupported-script-interpreter' ;;
    npm-preload)
      for implementation in "${implementations[@]}"; do
        assert_eq "$label $implementation resolved preload" 'key=NODE_OPTIONS path=web/tools/node-setup reason=node-preload-unresolved' \
          "$(sed -n 's/^lane-reach: job=web cause=opaque-step-env //p' "$SANDBOX/$implementation-log")"
      done ;;
  esac
  if [ -n "$env_refusal" ]; then
    for implementation in "${implementations[@]}"; do
      assert_eq "$label $implementation diagnostic" "cause=opaque-workflow-env $env_refusal" \
        "$(sed -n 's/^lane-reach: job=shell //p' "$SANDBOX/$implementation-log")"
    done
  fi
  web_evidence=''
  case "$label" in
    pnpm-proof-exec|pnpm-talk-node-version|pnpm-talk-workspace) web_evidence=hit ;;
    pnpm-proof-action-install|pnpm-proof-runner|pnpm-proof-mixed-runner*|pnpm-proof-manager-conflict|\
    pnpm-proof-boot-config|pnpm-proof-npm-ci-prefix)
      web_evidence=unread ;;
    vitest-disabled-sibling|vitest-ts-paths|vitest-ts-paths-shadow|vitest-scratch-path|\
    npm-run-input|npm-run-pre-input|npm-run-post-input|npm-install-script-input|npm-install-step-env|npm-computed-directory)
      web_evidence=hit ;;
    npm-run-claimed-*|npm-install-script-incomplete) web_evidence=unread ;;
    literal-runner-script-*) web_evidence=unread ;;
  esac
  if [ -n "$web_evidence" ]; then
    for implementation in "${implementations[@]}"; do
      assert_eq "$label $implementation-log web evidence" "$web_evidence" \
        "$(sed -n 's/^lane: name=web verdict=true .* evidence=\([a-z]*\)$/\1/p' "$SANDBOX/$implementation-log")"
    done
  fi
  if [ "$label" = vitest-scratch-path ]; then
    scratch="$SANDBOX/node_modules-cache"
    mkdir -p "$scratch/bin"
    # Apple's mktemp -d can choose the Darwin temporary directory over TMPDIR.
    real_mktemp="$(type -P mktemp)"
    cat >"$scratch/bin/mktemp" <<'SH'
#!/usr/bin/env bash
if [ "$#" -eq 1 ] && [ "$1" = -d ]; then
  exec "$LANE_REACH_REAL_MKTEMP" -d "$TMPDIR/lane-reach.XXXXXXXXXX"
fi
exec "$LANE_REACH_REAL_MKTEMP" "$@"
SH
    chmod +x "$scratch/bin/mktemp"
    (
      unset GITHUB_REPOSITORY GITHUB_JOB GITHUB_WORKFLOW_REF
      LANE_REACH_REAL_MKTEMP="$real_mktemp" TMPDIR="$scratch" PATH="$scratch/bin:$tools:$PATH" \
        GITHUB_REF="$push_ref" GITHUB_SHA="$head" GITHUB_EVENT_PATH="$SANDBOX/event" \
        "$cli" --event "$event" --base "$base" --head "$head" --queue-only-default true \
        --repo "$repo" --lanes-from "$trusted" --output "$SANDBOX/scratch-output"
    ) >"$SANDBOX/stdout" 2>"$SANDBOX/scratch-log" || { cat "$SANDBOX/scratch-log"; exit 1; }
    assert_eq "$label scratch path retains the lane despite its unrelated claim" true \
      "$(verdict web "$SANDBOX/scratch-output")"
    assert_eq "$label scratch path refusal" vitest-scratch-outside-changed-graph \
      "$(sed -n 's/^lane-reach: job=web cause=\([^ ]*\).*$/\1/p' "$SANDBOX/scratch-log")"
  fi
  if [ "$label" = queue-prerequisite ]; then
    assert_eq "$label has queue proof" queue_only=true "$(sed -n '/^queue_only=/p' "$SANDBOX/action")"
  fi
  case "$label" in
    runner-render-*)
      case "$label" in
        runner-render-miss|runner-render-shape-miss|runner-render-temp-fresh-miss)
          expected='false cause=render-unreached' ;;
        runner-render-shell|runner-render-no-claim|runner-render-temp-undeclared|\
        runner-render-temp-unsupported|runner-render-temp-tail|runner-render-fresh-condition)
          expected='true cause=derived-reach evidence=unread' ;;
        runner-render-unread-claim) expected='' ;;
        *) expected='true cause=derived-reach evidence=hit' ;;
      esac
      for implementation in "${implementations[@]}"; do
        actual="$(sed -n 's/^lane: name=web verdict=//p' "$SANDBOX/$implementation-log")"
        [ "$actual" = "$expected" ] || cat "$SANDBOX/$implementation-log" >&2
        assert_eq "$label $implementation web verdict and reach (${actual:-absent})" "$expected" "$actual"
      done
      expected_jobs=web
      [ "$web" != false ] || expected_jobs=''
      assert_eq "$label workflow job selection" "$expected_jobs" \
        "$(dispatch_workflow_jobs "$repo" "$SANDBOX/action" "$base" "$head" "$event" web)" ;;
  esac
  if [ -n "$expected_gate" ]; then
    assert_eq "$label render class" "change_class=render" "$(sed -n '/^change_class=/p' "$SANDBOX/action")"
    for implementation in "${implementations[@]}"; do
      assert_eq "$label $implementation global gate" "$expected_gate" \
        "$(sed -n '/^lanes=/s/^lanes=//p; /^lanes_cause=/s/^lanes_cause=//p' "$SANDBOX/$implementation" | paste -sd, -)"
    done
  fi
done <<'ROWS'
source|tools/input.sh|true||false|false
removed-source|tools/input.sh|true||false|false
shared-gate|tools/peer.sh|true||false|false
shell-workdir|tools/other/context.sh|true||false|false
shell-symlink|other/input.txt|true||false|false
deleted-workdir|check-cwd/only.txt|true||false|false
shell-parent-hop|tools/cache/only.txt|true||false|false
workflow-env|tools/input.sh|true||false|false||||||||false
workflow-env-sourced|tools/env-lib.sh|true||false|true||||||||false
workflow-env-config|ci/settings.toml|true||false|true||||||||false
workflow-env-claimed|orphan.settings|false||false|false||||||||true
workflow-env-step|tools/input.sh|true||false|false||||||||false
workflow-env-step-claimed|orphan.settings|false||false|false||||||||true
workflow-env-unreadable|tools/input.sh|true||true|true||||||||true
workflow-env-preload|tools/setup-lib.cjs|true||true|true||||||||true
workflow-env-wrapper|tools/wrap-lib.sh|true||false|true||||||||false
workflow-env-expression|tools/input.sh||||
workflow-env-absolute|tools/input.sh||||
workflow-env-bash-env-absolute|tools/input.sh||||
workflow-env-bash-env-blank|tools/input.sh||||
workflow-env-option|tools/input.sh||||
workflow-defaults|tools/input.sh||||
event-gate|tools/input.sh|true||false|false
event-gate-unguarded|tools/input.sh||||
vg-gates|tools/other/context.sh||||
scanner-direct|tools/other/context.sh||||
scanner-commented|tools/other/context.sh||||
scanner-extra-command|tools/other/context.sh||||
scanner-comment-expression|tools/other/context.sh||||
scanner-step-env|tools/other/context.sh||||
scanner-prefix|tools/check-fixed.sh||||
scanner-tail|tools/check.sh||||
scanner-installer-input|.agents/skills/commit-guards/scripts/install-gitleaks||||
scanner-cached|tools/other/context.sh||||
scanner-no-contract|tools/other/context.sh||||
scanner-wrong-owner|tools/other/context.sh||||
scanner-indirect|tools/other/context.sh||||
scanner-attributes|tools/other/context.sh||||
scanner-wrong-path|tools/other/context.sh||||
scanner-implicit-shell|tools/other/context.sh||||
scanner-opaque-prefix|tools/other/context.sh||||
scanner-setup-cache|tools/other/context.sh||||
scanner-setup-cache-after|.npmrc||||
scanner-setup-cache-off|web/spare-é.mjs||||
scanner-setup-cache-off-hit|web/café.mjs||||
scanner-setup-cache-false|tools/other/context.sh||||
scanner-setup-cache-pnpm|tools/other/context.sh||||
scanner-setup-probe-npm|tools/npm-probe.ini||||
scanner-setup-probe-yarn-classic|.yarn/releases/probe.cjs||||
scanner-setup-probe-yarn-modern|.yarn/releases/probe.cjs||||
scanner-setup-probe-yarn-env|.yarn/releases/probe.cjs||||
scanner-setup-probe-added|.yarnrc.yml||||
scanner-setup-probe-removed|.yarnrc.yml||||
scanner-inventory-unread|tools/other/context.sh||||
scanner-lock-unread|tools/other/context.sh||||
scanner-inventory-unread-installer|.agents/skills/commit-guards/scripts/install-gitleaks||||
scanner-lock-unread-installer|.agents/skills/commit-guards/scripts/install-gitleaks||||
agent-pair|.codex/agents/auditor.toml|true||false|false
command-pair|.claude/commands/audit.md.disabled|true||false|false
shell-unresolved|shared.mjs|true|true|true|true
cargo-path-dependency|cargo/leaf/src/lib.rs|false|true|false|false
cargo-external-child|cargo/spare/src/child.rs|false|true|false|false
cargo-linked-child|cargo/spare/src/input.txt|false|true|false|false
cargo-parent-hop|cargo/spare/cache/only.txt|false|true|false|false
cargo-passed-dependency|cargo/bridge/src/lib.rs|true|true|false|false
cargo-unread|cargo/spare/src/lib.rs|false|false|false|false
cargo-rustdoc-env|cargo/primary/doc-tool|false|true|false|false
cargo-metadata-env|cargo/primary/doc-tool|false|false|false|false
cargo-registry-dependency|tools/input.sh|true|true|true|true
cargo-added-target|cargo/primary/tests/added.rs|false|true|false|false
cargo-tests-link|cargo/primary/tests|false|true|false|false
cargo-src-link|cargo/primary/src|false|true|false|false
cargo-first-test-through-link|cargo/primary/suite/first.rs|false|true|false|false
cargo-explicit-link|cargo/spare/chosen|false|true|false|false
refused-claim-hit|cargo/spare/src/lib.rs|false|true|false|false
refused-claim-miss|tools/input.sh|true|false|false|false
refused-claim-shared|ops/toolchain.env|false|true|true|false
refused-claim-read|context.sh|true|true|false|false
refused-claim-pair|cargo/spare/src/lib.rs web/bridge.mjs|false|true|true|false
refused-claim-and-read|cargo/spare/src/lib.rs tools/input.sh|true|true|false|false
refused-unclaimed|ops/notes.txt|false|false|true|false
refused-proved-read|rust-toolchain.toml|false|true|false|false
refused-ordinary-read|ops/notes.txt|false|false|true|false
refused-executable|tools/run.py|true|false|false|false
refused-shell-only|cargo/primary/notes.txt|true|false|false|false
refused-vitest-package|web/package-lock.json|false|false|true|false
refused-build-script|cargo/primary/build.rs|false|true|false|false
refused-added-target|cargo/primary/tests/added.rs|false|true|false|false
refused-added-test|web/added.test.mjs|false|false|true|false
refused-vitest-config|web/added.test.mjs|false|false|true|false
refused-import-package|lib/package.json|false|false|true|false
refused-import-tsconfig|lib/tsconfig.json|false|false|true|false
refused-runner|bin/run|true|false|false|false
checkout-path|tools/input.sh|true|false|false|false
restored-workdir|subject/restored.txt|false|true|false|false
symlink-workdir|subject|false|true|false|false
linked-workdir-target|cargo/primary/src/lib.rs|false|true|false|false
linked-workdir-swap|crates|false|true|false|false
linked-workdir-miss|tools/input.sh|true|false|false|false
cargo-tool-failure|tools/input.sh|true|true|true|true
vitest-owner-unresolved|.codex/skills/math/SKILL.md|true||true|true|merge_group|true,derived-reach
vitest-changed-unread|web/back\slash.mjs|false||true|false
vitest-import|web/café.mjs|false||true|false
vitest-step-env|web/spare-é.mjs|false||false|false
vitest-step-env-compound|web/spare-é.mjs|false||true|false
vitest-step-env-embedded|web/spare-é.mjs|false||true|false
vitest-step-env-adjacent|web/spare-é.mjs|false||true|false
vitest-step-env-unsupported|web/spare-é.mjs|false||true|false
vitest-step-env-path|web/spare-é.mjs|false||true|false
vitest-step-env-option|web/spare-é.mjs|false||true|false
vitest-step-env-bash-env|web/spare-é.mjs|false||true|false
vitest-step-env-node-options|web/spare-é.mjs|false||true|false
vitest-step-env-node-ca|tools/ca-fixture.pem|false||true|false
vitest-step-env-npm-config|web/spare-é.mjs|false||true|false
vitest-step-env-loader|web/spare-é.mjs|false||true|false
vitest-step-env-path-key|web/spare-é.mjs|false||true|false
vitest-package-sibling|.codex/skills/math/sibling.mjs|||true||merge_group|true,derived-reach
vitest-copilot-sibling|.github/skills/math/sibling.mjs|||true||merge_group|true,derived-reach
vitest-disabled-sibling|.github/skills/math/sibling.mjs|||true|
vitest-unowned-disabled|.github/skills/math/sibling.mjs|||true|
vitest-alias-read|web/src/aliased.ts|||true|
vitest-alias-unread|web/spare-é.mjs|||false|
vitest-alias-link|lib/aliased.ts|||true|
vitest-ts-paths|lib/aliased.ts|||true|
vitest-ts-paths-shadow|lib/aliased.js|||true|
vitest-scratch-path|lib/aliased.ts|||true|
vitest-setup-import|web/src/setup-helper.ts|||true|
vitest-setup-suffix|lib/aliased.ts|||true|
vitest-pruned-alias|web/src/node_modules-info.ts|||true|
vitest-comment-boundary|web/spare-é.mjs|||true|
vitest-computed-config|web/spare-é.mjs|||true|
vitest-process|web/spare-é.mjs|||false|
vitest-fetch|web/spare-é.mjs|||false|
vitest-import-meta|web/spare-é.mjs|||false|
vitest-node-builtin|web/spare-é.mjs|||false|
vitest-file-url|web/spare-é.mjs|||true|
vitest-unread|web/spare-é.mjs|false||false|false
vitest-ancestor-config|vite.config.mjs|false||true|false
vitest-root-config|lib/new.test.mjs|false|false|true|false
vitest-local-config|lib/new.test.mjs|false|false|true|false
vitest-import-link|lib/linked.mjs|false||true|false
vitest-import-link-after-link|lib/linked.mjs|false||true|false
vitest-import-link-extensionless|lib/linked.mjs|false||true|false
vitest-import-link-parent-hop|lib/linked.mjs|false||true|false
cargo-unresolved-vitest-unread|web/spare-é.mjs|false|true|false|false
claim-beside-unread|cargo/spare/notes.txt web/spare-é.mjs|true|true|false|false
vitest-external|shared.mjs|true||true|false
vitest-refused-import|shared.mjs|false||true|false
queue-prerequisite|shared.mjs|true||true|true|pull_request
shared-runtime|shared.mjs|true||true|true
runtime-only|runtime-only.mjs|||true|
computed-import|web/shared.mjs-runtime.mjs|||true|
vitest-inherited|tsconfig.json|true|true|true|true
vitest-unresolved-import|tools/input.sh|true|true|true|true
installed|.codex/skills/math/SKILL.md|true||false|true|merge_group|true,derived-reach
installed-push|.codex/skills/math/SKILL.md|true||false|true|push|true,derived-reach
push-unresolved|tsconfig.json|true|true|true|true|push
queued-render-push|.codex/skills/math/SKILL.md|false|false|false|false|push|false,queue-only
feature-render-push|.codex/skills/math/SKILL.md|false||||push|false,render
aggregate-render|.codex/skills/math/SKILL.md|false||||merge_group|false,render
runner-render-miss|.github/agents/auditor.agent.md .kendex-generated.json|||false||merge_group|true,derived-reach
runner-render-read|.agents/skills/math/scripts/check.sh .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-claim|.codex/agents/auditor.toml .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-shell|.github/agents/auditor.agent.md .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-shape-miss|.github/agents/auditor.agent.md .kendex-generated.json|||false||merge_group|true,derived-reach
runner-render-shape-claim|.codex/agents/auditor.toml .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-no-claim|.github/agents/auditor.agent.md .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-unread-claim|.github/agents/auditor.agent.md .kendex-generated.json|||||merge_group|true,lane-reach-unreadable
runner-render-temp-fresh-miss|.github/agents/auditor.agent.md .kendex-generated.json|||false||merge_group|true,derived-reach
runner-render-temp-fresh-hit|.codex/agents/auditor.toml .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-temp-undeclared|.github/agents/auditor.agent.md .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-temp-unsupported|.github/agents/auditor.agent.md .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-temp-tail|.github/agents/auditor.agent.md .kendex-generated.json|||true||merge_group|true,derived-reach
runner-render-fresh-condition|.github/agents/auditor.agent.md .kendex-generated.json|||true||merge_group|true,derived-reach
indexed-render|.codex/skills/math/SKILL.md|||||merge_group|true,lane-reach-unreadable
aliased-render|.codex/skills/math/SKILL.md|||||merge_group|true,lane-reach-unreadable
unplaced-addition|unplaced.txt|false|true|false|false
reasoned-exception|external.settings|true|true|true|true
shared-root-config|package.json|true||true|true
checkout-attributes|.gitattributes|true|true|true|true
nested-attributes|tools/.gitattributes|true|true|true|true
dispatch-helper|.agents/skills/math/scripts/lib/md-refs.awk|||||||true|true|false|derived-reach
dispatch-host-source|bin/markdown.sh|||||||false|true|false|derived-reach
dispatch-unrelated|bin/other.txt|||||||false|false|true|derived-reach
dispatch-unmapped|bin/other.txt||||||||||lane-reach-unreadable
dispatch-unresolved|bin/other.txt|||||||true|true|true|derived-reach
dispatch-scan-prerequisite|bin/markdown.sh|||||||false|true||derived-reach
dispatch-scan-readme|README.md||||||||||trivial|false
dispatch-scan-gated|bin/markdown.sh||||||||||lane-reach-unreadable
dispatch-opaque-prefix|bin/other.txt|||||||true|true|true|derived-reach
dispatch-opaque-host|bin/unplaced.txt|||||||false|true|false|derived-reach
dispatch-wrong-event|bin/other.txt||||||||||lane-reach-unreadable
dispatch-fleet-fixture|bin/host.txt|||||||false|true|false|derived-reach
dispatch-fleet-step|bin/markdown.sh|||||||false|true|false|derived-reach
dispatch-fleet-added|bin/fixtures/check-other/added.sh|||||||false|false|true|derived-reach
dispatch-fleet-python|bin/unplaced.txt|||||||false|false|true|derived-reach
dispatch-fleet-brace|bin/top.txt|||||||true|true|true|derived-reach
dispatch-fleet-brace-comment|bin/top.txt|||||||true|true|true|derived-reach
dispatch-fleet-brace-heredoc|bin/top.txt|||||||true|true|true|derived-reach
dispatch-fleet-open-single|bin/other.txt|||||||true|true|true|derived-reach
dispatch-fleet-open-nbsp-comment|bin/other.txt|||||||true|true|true|derived-reach
dispatch-fleet-open-double|bin/other.txt|||||||true|true|true|derived-reach
dispatch-fleet-open-backtick|bin/other.txt|||||||true|true|true|derived-reach
dispatch-fleet-open-substitution|bin/other.txt|||||||true|true|true|derived-reach
dispatch-fleet-open-ansi-c|bin/other.txt|||||||true|true|true|derived-reach
dispatch-fleet-newline|run.sh|||||||false|false|true|derived-reach
dispatch-fleet-queue-claimed|skills/review-gate/standard.json|||||pull_request||false|false|false|derived-reach
dispatch-fleet-queue-derived|bin/host.txt|||||pull_request||false|false|false|derived-reach
dispatch-fleet-queue-unproved|skills/review-gate/scripts/x.txt|||||pull_request||false|true|false|derived-reach
pnpm-talk-gitignore|.gitignore|||false|
pnpm-talk-node-version|.nvmrc|||true|
pnpm-talk-workspace|pnpm-workspace.yaml|||true|
pnpm-command-cd|.gitignore|||true|
pnpm-command-or|.gitignore|||true|
pnpm-command-semicolon|.gitignore|||true|
pnpm-command-pipe|.gitignore|||true|
pnpm-command-environment|.gitignore|||true|
pnpm-command-computed|.npmrc|||true|
pnpm-command-computed-npm|.npmrc|||true|
pnpm-command-npm|.gitignore|||true|
pnpm-command-argument|.gitignore|||false|
pnpm-ancestor-workspace|pnpm-workspace.yaml|||true|
pnpm-ancestor-npmrc|.npmrc|||true|
pnpm-ancestor-pnpmfile|.pnpmfile.cjs|||true|
pnpm-ancestor-gitignore|.gitignore|||false|
pnpm-setup-gitignore|.gitignore|||false|
pnpm-variant-input|.gitignore|||true|
pnpm-variant-volta|.gitignore|||true|
pnpm-variant-newline|.gitignore|||true|
pnpm-variant-pnpm|prisma/schema.prisma|||true|
pnpm-proof-registry-install|.gitignore|||false|
pnpm-proof-importer-meta|.gitignore|||false|
pnpm-proof-invalid-pin|.gitignore|||true|
pnpm-proof-action-install|.pnpmfile.cjs|||true|
pnpm-proof-runner|.gitignore|||true|
pnpm-proof-mixed-runner|tools/pnpm-hook.cjs|||true|
pnpm-proof-mixed-runner-opaque-prefix|tools/pnpm-hook.cjs|||true|
pnpm-proof-mixed-runner-continued|tools/pnpm-hook.cjs|||true|
pnpm-proof-manager-conflict|.gitignore|||true|
pnpm-proof-dev-manager-conflict|.gitignore|||true|
pnpm-proof-manager-old|.gitignore|||true|
pnpm-proof-manager-missing|.gitignore|||true|
pnpm-proof-modern-allowlist|.gitignore|||true|
pnpm-proof-legacy-allowlist|.gitignore|||true|
pnpm-proof-peer-lock|.gitignore|||false|
pnpm-proof-boot-lock|.gitignore|||false|
pnpm-proof-boot-config|.gitignore|||true|
pnpm-proof-boot-mismatch|.gitignore|||true|
pnpm-proof-peer-unresolved|.gitignore|||true|
pnpm-proof-skip-builds|.gitignore|||false|
pnpm-proof-needs-build|.gitignore|||true|
pnpm-proof-implicit-reinstall|.gitignore|||true|
pnpm-proof-hook|.gitignore|||true|
pnpm-proof-local|.gitignore|||true|
pnpm-proof-lifecycle|.gitignore|||true|
pnpm-proof-workspace-link|.gitignore|||true|
pnpm-proof-workspace-glob|.gitignore|||true|
pnpm-proof-verification-disabled|.gitignore|||false|
pnpm-proof-npm-ci-prefix|.gitignore|||true|
pnpm-proof-exec|src/test.ts|||true|
web-site-proved-docs|src/content/docs/overview.md||||
web-site-proved-code|src/content/pages.ts src/other.ts src/test.ts||||
web-site-upstream|src/content/docs/overview.md||||
web-site-render-docs|src/content/docs/overview.md||||
web-site-render-code|src/app/layout.tsx||||
web-site-setup-env|src/content/docs/overview.md||||
web-site-setup-undeclared|src/content/docs/overview.md||||
web-site-setup-quoted-runner|src/content/docs/overview.md||||
web-site-setup-unrelated-runner|src/content/docs/overview.md||||
web-site-setup-unset-version|src/content/docs/overview.md||||
web-site-setup-step-env|src/content/docs/overview.md||||
web-site-setup-job-env|src/content/docs/overview.md||||
web-site-setup-other-runner|src/content/docs/overview.md||||
literal-matrix|tools/unrelated.txt|||false|
literal-matrix-read|tools/ci.config|||true|
literal-matrix-computed|tools/unrelated.txt|||true|
literal-runner-fallback|tools/unrelated.txt|||false|
literal-runner-fallback-read|tools/input.sh|||true|
literal-runner-fallback-no-matrix|tools/unrelated.txt|||false|
literal-runner-os|tools/unrelated.txt|||true|
literal-runner-arch|tools/unrelated.txt|||true|
literal-runner-shell|tools/unrelated.txt|||true|
literal-runner-script-args|tools/ARM64.config|||true|
literal-runner-script-read|tools/ARM64.config|||true|
literal-runner-script-early|tools/ARM64.config|||true|
literal-runner-fixed-after-pnpm|tools/unrelated.txt|||true|
literal-runner-label|tools/unrelated.txt|||true|
literal-runner-computed|tools/unrelated.txt|||true|
literal-runner-cache-restore|tools/unrelated.txt|||true|
literal-runner-cache-install|tools/unrelated.txt|||true|
literal-runner-cache-derived-path|tools/unrelated.txt|||true|
literal-step|tools/unrelated.txt|||false|
literal-step-read|tools/env-lib.sh|||true|
literal-step-if-computed|tools/unrelated.txt|||true|
literal-step-env-computed|tools/unrelated.txt|||true|
literal-job-env|tools/unrelated.txt|||false|
literal-job-env-read|tools/ci.config|||true|
literal-job-env-computed|tools/unrelated.txt|||true|
literal-job-path|tools/path-input.config|||true|
npm-ci-unrelated|tools/unrelated.txt|||false|
npm-ci-config-input|.npmrc|||true|
npm-run-unrelated|tools/unrelated.txt|||false|
npm-fresh-undeclared|tools/unrelated.txt|||true|
npm-fresh-declared|tools/unrelated.txt|||false|
npm-run-input|tools/npm-input.config|||true|
npm-run-pre-input|tools/npm-pre.config|||true|
npm-run-post-input|tools/npm-post.config|||true|
npm-run-claimed-input|tools/npm-input.config|||true|
npm-run-claimed-manifest|npm-project/package.json|||true|
npm-run-claimed-prefix-setup-input|tools/npm-node-version|||true|
npm-run-claimed-prefix-shell-input|tools/npm-prefix.config|||true|
npm-run-claimed-tail-setup-input|tools/npm-node-version|||true|
npm-run-claimed-tail-shell-input|tools/npm-prefix.config|||true|
npm-run-claimed-incomplete|tools/npm-prefix.config|||true|
npm-computed-directory|tools/npm-input.config|||true|
npm-selected-install|tools/unrelated.txt|||false|
npm-selected-install-claim|tools/unrelated.txt|||false|
npm-context-same-step|tools/npm-input.config|||true|
npm-context-compound|tools/npm-input.config|||true|
npm-context-checkout-path|tools/npm-input.config|||true|
npm-context-removed|npm-project|||true|
npm-installed-bin|tools/unrelated.txt|||true|
npm-install-script-unrelated|tools/unrelated.txt|||false|
npm-install-script-input|tools/npm-input.config|||true|
npm-install-step-env|tools/npm-input.config|||true|
npm-install-script-incomplete|tools/npm-after.config|||true|
npm-package-bin|tools/unrelated.txt|||true|
npm-ancestor-bin|tools/unrelated.txt|||true|
npm-helper-bin|tools/unrelated.txt|||true|
npm-legacy-lock|tools/unrelated.txt|||true|
npm-computed-script|tools/unrelated.txt|||true|
npm-script-retained|tools/unrelated.txt|||true|
npm-config-claim|tools/unrelated.txt|||false|
npm-lifecycle|tools/unrelated.txt|||true|
npm-project-lifecycle|tools/npm-input.config|||true|
npm-linked-lifecycle|tools/npm-input.config|||true|
npm-preload|tools/npm-input.config|||true|
npm-prefixed-install|tools/npm-input.config|||true|
npm-global-option|tools/npm-input.config|||true|
npm-ref-mismatch|tools/unrelated.txt|||true||pull_request
npm-unsupported-invocation|tools/unrelated.txt|||false|
vercel-retained|tools/unrelated.txt|||true|
vercel-after-pnpm|tools/unrelated.txt|||true|
ROWS
require_rows "derived lane reach" "$rows"
report "derived lane reach"
