#!/usr/bin/env bash
# The CI command runs the CANDIDATE's checker on the candidate spec and
# rejects stale generated files. This repository is the package's source, so
# a change to the renderer or the derivation is judged by itself; the trusted
# default-branch checker is the consumer rule, and here it reported drift by
# construction on every such change.
# Inputs: .github/workflows/skill-tests.yml, skills/github-repository-settings/scripts/,
# skills/github-repository-settings/SKILL.md, skills/github-repository-settings/schemas/renders.md.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP_ROOT="$(mktemp -d)" || { echo 'bot-instructions-test: scratch=mktemp-failed' >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo 'bot-instructions-test: scratch=not-a-directory' >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo 'bot-instructions-test: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT
candidate="$TMP_ROOT/candidate"
spec="$candidate/skills/github-repository-settings"
mkdir -p "$candidate/skills"
cp -R "$REPO/skills/github-repository-settings" "$spec"
git -C "$candidate" init -q
git -C "$candidate" config gc.auto 0
git -C "$candidate" config maintenance.auto false
printf '%s\n' '[bot-instructions]' 'schema = 1' \
  '[bot-instructions.repo]' 'name = "fixture"' 'summary = "A fixture repository."' \
  '[bot-instructions.bots]' 'codex = true' 'copilot = true' >"$candidate/kendex.toml"
printf '# Fixture\n\n## Code Review Rules\n' >"$candidate/AGENTS.md"
checker="$spec/scripts/bot-instructions"
status=0
output="$("$checker" adopt --repo "$candidate" --spec "$spec" 2>&1)" || status=$?
if [ "$status" -ne 0 ] && { [ "$status" -ne 1 ] || [[ "$output" != *"agents-region:"* ]]; }; then
  printf 'FAIL setup: adopt exited %s\n%s\n' "$status" "$output" >&2
  exit 1
fi
"$checker" render --repo "$candidate" --spec "$spec"

command="$(awk '
  $1 == "-" && $2 == "id:" && $3 == "review-settings-check" { selected = 1; next }
  selected && $1 == "run:" { sub(/^[[:space:]]*run:[[:space:]]*/, ""); print; found++; selected = 0 }
  END { if (found != 1) exit 1 }
' "$REPO/.github/workflows/skill-tests.yml")" || exit 1
pass_count=0
for check in clean drift candidate; do
  case "$check" in
    clean) expected=0 ;;
    drift)
      printf '\nStale instructions.\n' >>"$candidate/.github/copilot-instructions.md"
      expected=1 ;;
    candidate)
      printf '#!/usr/bin/env bash\nexit 3\n' >"$checker"
      expected=3 ;;
  esac
  status=0
  output="$(cd "$TMP_ROOT" && "$BASH" -c "$command" 2>&1)" || status=$?
  if [ "$status" -ne "$expected" ] ||
    { [ "$check" = drift ] && [[ "$output" != *"drift:"*"[.github/copilot-instructions.md]"* ]]; }; then
    printf 'FAIL %s: exit %s (expected %s)\n%s\n' "$check" "$status" "$expected" "$output" >&2
    exit 1
  fi
  pass_count=$((pass_count + 1))
  printf 'pass: %s\n' "$check"
done
printf 'pass: %s   fail: 0\n' "$pass_count"
