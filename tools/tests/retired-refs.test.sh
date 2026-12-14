#!/usr/bin/env bash
# tools/retired-refs: each offence kind it reports on a planted world, the
# install and fixture paths it allows, and its refusal of an unreadable tree.
# Inputs: tools/retired-refs
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO/tools/retired-refs"
TMP_ROOT="$(mktemp -d)" || { echo "retired-refs.test: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "retired-refs.test: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "retired-refs.test: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf '  ok    %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf '  FAIL  %s\n        %s\n' "$1" "${2:-}"; }

# A world that holds every allowed form of the name and no offence: an
# install path, a variable-rooted fixture path and the [retired] row itself.
world="$TMP_ROOT/world"
mkdir -p "$world/skills/live" "$world/hooks" "$world/tools"
git -C "$world" init -q
git -C "$world" config gc.auto 0
git -C "$world" config maintenance.auto false
printf '[retired.skills]\nretired-demo = ""\n\n[bundles.base]\nskills = ["live"]\n' >"$world/kendex.toml"
printf '[skills.live]\nsource = "."\n' >"$world/kendex-local.toml"
printf '[".agents/skills/live/SKILL.md"]\n' >"$world/.kendex-generated.json"
printf -- '---\nname: live\ndependencies:\n  required: [other]\n---\n\n# Live\n' >"$world/skills/live/SKILL.md"
printf '#!/usr/bin/env bash\n# ---\n# name: h\n# requires-skills: [live]\n# ---\n' >"$world/hooks/h.sh"
# shellcheck disable=SC2016 # literal fixture text
printf 'cp -R "$catalog/skills/retired-demo/x" .agents/skills/retired-demo\n' >"$world/tools/fixture"
git -C "$world" add -A

# label | the planted offence | the offence key expected, or the exit status
while IFS='|' read -r label plant expected; do
  case_root="$TMP_ROOT/case-$PASS-$FAIL"
  cp -R "$world" "$case_root"
  case "$plant" in
    none) ;;
    tracked)
      mkdir -p "$case_root/.agents/skills/retired-demo"
      printf 'x\n' >"$case_root/.agents/skills/retired-demo/SKILL.md" ;;
    inventory) printf '[".claude/skills/retired-demo"]\n' >"$case_root/.kendex-generated.json" ;;
    bundle) printf '[bundles.old]\nskills = ["retired-demo"]\n' >>"$case_root/kendex.toml" ;;
    table) printf '[skills.retired-demo]\nsource = "."\n' >>"$case_root/kendex-local.toml" ;;
    skill-dependency)
      sed 's/required: \[other\]/optional: [other, retired-demo]/' "$world/skills/live/SKILL.md" \
        >"$case_root/skills/live/SKILL.md" ;;
    hook-dependency)
      sed 's/requires-skills: \[live\]/requires-skills: [live, retired-demo]/' "$world/hooks/h.sh" \
        >"$case_root/hooks/h.sh" ;;
    path) printf 'run skills/retired-demo/scripts/run\n' >"$case_root/tools/caller" ;;
    link) printf 'https://github.com/o/r/blob/main/skills/retired-demo/README.md\n' >"$case_root/tools/doc.md" ;;
    broken-manifest) printf '[bundles\n' >>"$case_root/kendex.toml" ;;
    *) bad "$label" "unknown plant $plant"; continue ;;
  esac
  git -C "$case_root" add -A
  status=0
  out="$(cd -- "$case_root/tools" && "$SCRIPT" 2>&1)" || status=$?
  kinds="$(sed -n 's/^retired-packages: offence=\([a-z]*\) .*/\1/p' <<<"$out" | sort -u | tr '\n' ' ')"
  case "$expected" in
    clean) want_status=0 want_kinds="" ;;
    unreadable) want_status=2 want_kinds="" ;;
    *) want_status=1 want_kinds="$expected " ;;
  esac
  if [ "$status" -eq "$want_status" ] && [ "$kinds" = "$want_kinds" ]; then
    ok "$label"
  else
    bad "$label" "exit $status, offences [$kinds]: $out"
  fi
done <<'ROWS'
install and fixture paths are allowed|none|clean
a tracked file under the package directory is an offence|tracked|tracked
an inventory row for the package is an offence|inventory|inventory
a bundle naming the package is an offence|bundle|manifest
a manifest table declaring the package is an offence|table|manifest
a skill dependency on the package is an offence|skill-dependency|dependency
a hook dependency on the package is an offence|hook-dependency|dependency
a repository path into the package is an offence|path|reference
a GitHub link into the package is an offence|link|reference
an unparseable manifest reaches no verdict|broken-manifest|unreadable
ROWS

printf 'retired-refs.test: %d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ] && [ "$PASS" -gt 0 ]
