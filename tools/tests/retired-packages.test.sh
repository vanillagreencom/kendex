#!/usr/bin/env bash
# A skill this catalog retires leaves no repository path that still needs it.
# For each name under kendex.toml's [retired.skills], scan prints one keyed
# line per offence and exits 1 on any, or 2 when it cannot read the tree:
#   tracked     a tracked file under a skills/<name>/ directory at any root
#   inventory   a .kendex-generated.json row under such a directory
#   manifest    a [skills.<name>] table, or a list member naming it, in
#               kendex.toml outside [retired] or in kendex-local.toml
#   dependency  a required, optional or requires-skills list naming it in a
#               skill's or a hook's frontmatter
#   reference   a repository-anchored path into skills/<name>/, or a GitHub
#               blob or tree link to one
# A path behind `/` or a variable is an install or fixture path: a consumer's
# retained install and a self-contained fixture still hold one. The lock is
# not read, since tools/lock-record re-records it after the merge.
# Inputs: kendex.toml, kendex-local.toml, .kendex-generated.json, skills/,
# hooks/, .agents/, .claude/, .github/, tools/, crates/.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP_ROOT="$(mktemp -d)" || { echo "retired-packages.test: scratch=mktemp-failed" >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "retired-packages.test: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo "retired-packages.test: scratch=resolve-failed" >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf '  ok    %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf '  FAIL  %s\n        %s\n' "$1" "${2:-}"; }

scan() { # ROOT NAME
  python3 -I - "$1" "$2" <<'PY'
import json, re, subprocess, sys, tomllib
from pathlib import Path

root, name = Path(sys.argv[1]), sys.argv[2]


def unreadable(what, detail):
    print(f"retired-packages: unreadable={what} name={name} {detail}", file=sys.stderr)
    sys.exit(2)


def git(*args, ok=(0,)):
    run = subprocess.run(["git", "-C", str(root), *args], capture_output=True)
    if run.returncode not in ok:
        unreadable("git", f"args={args[0]} status={run.returncode}")
    return run


found = []


def offence(kind, where):
    found.append(f"retired-packages: offence={kind} name={name} at={where}")


under = re.compile(r"(^|/)skills/" + re.escape(name) + r"(/|$)")
tracked = [p for p in git("ls-files", "-z").stdout.decode().split("\0") if p]
if not tracked:
    unreadable("ls-files", "cause=empty")
for path in tracked:
    if under.search(path):
        offence("tracked", path)

try:
    rows = json.loads((root / ".kendex-generated.json").read_text())
except (OSError, ValueError) as exc:
    unreadable("inventory", f"cause={type(exc).__name__}")
for row in rows:
    if under.search(row):
        offence("inventory", row)


def members(value, where):
    if isinstance(value, dict):
        for key, inner in value.items():
            yield from members(inner, f"{where}.{key}" if where else key)
    elif isinstance(value, list):
        for inner in value:
            if inner == name:
                yield where
            else:
                yield from members(inner, where)


for manifest in ("kendex.toml", "kendex-local.toml"):
    if manifest == "kendex-local.toml" and manifest not in tracked:
        continue
    try:
        data = tomllib.loads((root / manifest).read_text())
    except (OSError, ValueError) as exc:
        unreadable("manifest", f"file={manifest} cause={type(exc).__name__}")
    if manifest == "kendex.toml":
        data.pop("retired", None)
    if name in data.get("skills", {}):
        offence("manifest", f"{manifest}:[skills.{name}]")
    for where in members(data, ""):
        offence("manifest", f"{manifest}:[{where}]")

# Frontmatter is the first block between two fence lines, after a hook's
# shebang; its dependency lists are inline.
listed = re.compile(r"^(?:#\s*)?\s*(required|optional|requires-skills)\s*:\s*\[([^\]]*)\]\s*$")
for path in tracked:
    if re.fullmatch(r"skills/[^/]+/SKILL\.md", path):
        fence = "---"
    elif re.fullmatch(r"hooks/[^/]+", path):
        fence = "# ---"
    else:
        continue
    try:
        lines = (root / path).read_text().splitlines()
    except (OSError, UnicodeDecodeError) as exc:
        unreadable("frontmatter", f"file={path} cause={type(exc).__name__}")
    start = next((i for i, line in enumerate(lines[:2]) if line.rstrip() == fence), None)
    if start is None:
        continue
    for line in lines[start + 1:]:
        if line.rstrip() == fence:
            break
        match = listed.match(line)
        if match and name in [item.strip().strip("\"'") for item in match.group(2).split(",")]:
            offence("dependency", f"{path}:{match.group(1)}")

literal = "".join("\\" + c if c in ".[]()*+?{}|^$\\" else c for c in name)
anchored = r"(^|[^[:alnum:]_./$@{}-])skills/" + literal + r"(/|$|[^[:alnum:]_.-])"
link = r"/(blob|tree)/[^/[:space:]]+/skills/" + literal + r"(/|$)"
grep = git("grep", "-I", "-n", "-E", "-e", anchored, "-e", link,
           "--", ".", ":!.kendex-lock.json", ok=(0, 1))
for hit in grep.stdout.decode(errors="replace").splitlines():
    path, line, _ = hit.split(":", 2)
    offence("reference", f"{path}:{line}")

print("\n".join(found))
sys.exit(1 if found else 0)
PY
}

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
  out="$(scan "$case_root" retired-demo 2>&1)" || status=$?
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

# The repository itself, over every name it retires.
names="$(python3 -I -c 'import sys, tomllib
print("\n".join(tomllib.load(open(sys.argv[1], "rb")).get("retired", {}).get("skills", {})))' "$REPO/kendex.toml")" ||
  { bad "the retired skills read" "kendex.toml did not parse"; names=""; }
if grep -qxF bot-instructions <<<"$names"; then
  ok "the retired skills read includes bot-instructions"
else
  bad "the retired skills read includes bot-instructions" "read: [$names]"
fi
while IFS= read -r name; do
  [ -n "$name" ] || continue
  status=0
  out="$(scan "$REPO" "$name" 2>&1)" || status=$?
  if [ "$status" -eq 0 ]; then
    ok "nothing in the repository needs $name"
  else
    bad "nothing in the repository needs $name" "exit $status: $out"
  fi
done <<<"$names"

printf 'retired-packages.test: %d passed, %d failed\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ] && [ "$PASS" -gt 0 ]
