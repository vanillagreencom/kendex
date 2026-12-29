#!/usr/bin/env bash
# Inputs: skills/github-repository-settings/scripts/, skills/github-repository-settings/schemas/repo-toml.md,
# tools/tests/fixtures/review-predecessor/.
# One class per diff, at every class and every boundary, and standard for
# every diff the script cannot prove into a narrower one.
#
# The render rows in the table below stand a `kendex` on PATH that records its
# calls and answers with the document the row names. The customized-consumer
# rows further down stand no double at all: they install and refresh a real
# consumer with a real `kendex`: in kendex's own source tree the one that tree
# builds, and elsewhere the one on PATH. That program is the judgement
# the script delegates to, not a copy of it: what these rows pin is that the
# script calls it with `--json` and the base harness-only resolved, answers to
# its verdict, to the counts its document reports AND to the positions its
# passing rows print, and calls it only in a private checkout of the head
# commit: never in the judged checkout, whose git directory could hand it a
# script to run and whose working tree need not be that commit.
#
# The binary those rows run is the one the workflow that supplies it builds
# from the checkout: `.github/workflows/skill-tests.yml` § kendex, for the
# change-scope render rows, so the rows judge the classifier beside the verify
# it ships with.
set -euo pipefail
# shellcheck source=lib/sandbox.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib/sandbox.sh"
repo="$(new_repo change-scope)"
commit_paths "$repo" baseline seed.txt
base="$(git -C "$repo" rev-parse HEAD)"

# The dependency double. It answers `--version` with a version of its own and
# records nothing for it. The help mode advertises or refuses the new flag.
# Every proof invocation it records with the tree it
# ran in, the commit checked out there and how many arming records its git
# directories hold, prints the ledger line the row chose, and exits with the
# row's status.
stub_bin="$SANDBOX/stub-bin"
mkdir -p "$stub_bin"
cat >"$stub_bin/kendex" <<'STUB'
#!/usr/bin/env bash
[ "$*" != --version ] || { echo 'kendex 0.0.0-stub'; exit 0; }
if [ "$*" = 'verify --help' ]; then
  printf '%s\n' "$*" >>"$KENDEX_STUB_HELP_CALLS"
  case "$(cat "$KENDEX_STUB_HELP")" in
    supported) echo '  --bot-instructions-from <DIR>' ;;
    both) printf '%s\n' '  --bot-instructions-from <DIR>' '  --github-repository-settings-from <DIR>' ;;
    record-trails) printf '%s\n' '  --bot-instructions-from <DIR>' '  --allow-record-trails' ;;
    legacy) echo '  --scope <SCOPE> --json' ;;
    unavailable) exit 2 ;;
  esac
  exit 0
fi
printf '%s\n' "$*" >>"$KENDEX_STUB_CALLS"
bot_instructions=false
allow_record_trails=false
for arg in "$@"; do
  [ "$arg" != --bot-instructions-from ] || bot_instructions=true
  [ "$arg" != --allow-record-trails ] || allow_record_trails=true
done
help="$(cat "$KENDEX_STUB_HELP")"
case "$bot_instructions:$help" in
  false:*|true:supported|true:both|true:record-trails) ;;
  *) echo "error: unexpected argument '--bot-instructions-from'" >&2; exit 2 ;;
esac
if [ "$allow_record_trails" = true ]; then
  [ "$help" = record-trails ] || exit 2
  [[ " $* " == *' --base '* && " $* " == *' --at-record '* ]] || exit 2
fi
records=0
for dir in "$(git rev-parse --git-common-dir)" "$(git rev-parse --git-dir)"; do
  [ ! -d "$dir/kendex/armed" ] || records=$((records + 1))
done
printf 'head=%s records=%s\n' "$(git rev-parse HEAD)" "$records" >>"$KENDEX_STUB_TREES"
status="$(cat "$KENDEX_STUB_STATUS")"
if [ "$status" = record-trails ]; then
  jq --argjson allowed "$allow_record_trails" '.clean = $allowed' "$KENDEX_STUB_LEDGER"
  [ "$allow_record_trails" = true ] && exit 0
  exit 1
elif [ "$bot_instructions" = true ]; then
  cat "$KENDEX_STUB_LEDGER"
else
  jq 'if .rows then .rows |= map(select(.kind != "bot-instructions")) else . end' "$KENDEX_STUB_LEDGER"
fi
cat "$KENDEX_STUB_SAYS" >&2
exit "$status"
STUB
chmod +x "$stub_bin/kendex"
export KENDEX_STUB_STATUS="$SANDBOX/kendex-status"
export KENDEX_STUB_LEDGER="$SANDBOX/kendex-ledger"
export KENDEX_STUB_CALLS="$SANDBOX/kendex-calls"
export KENDEX_STUB_TREES="$SANDBOX/kendex-trees"
export KENDEX_STUB_HELP="$SANDBOX/kendex-help"
export KENDEX_STUB_HELP_CALLS="$SANDBOX/kendex-help-calls"
# What the stub says on stderr beside the document: verify's human rows,
# for the row that pins them being carried to a refusal.
export KENDEX_STUB_SAYS="$SANDBOX/kendex-says"

# The document a passing run prints for the sandbox consumer: one row per
# kind that renders there, each with the positions the engine resolved — a
# skill's tree, an agent's file, a hook's script beside the registry file it
# writes keys in, the Claude shim, and the two bookkeeping files, owned from
# their own rows and by name to nobody. FOREIGN is what the hook's keys
# position says about the rest of `.pi/settings.json`; AGENT_STATE the agent
# row's state, so one document stands for a run with one failing row.
document() { # FOREIGN HOOK_STATE FAILED [without]
  local rows
  rows='{"scope":"project","root":"/r","kind":"skill","name":"orch","harness":"claude","state":"ok","positions":[{"path":".agents/skills/orch","owns":"tree"}]},
{"scope":"project","root":"/r","kind":"agent","name":"rust","harness":"claude","state":"ok","positions":[{"path":".claude/agents/rust.md","owns":"file"}]},
{"scope":"project","root":"/r","kind":"hook","name":"guard","harness":"pi","state":"'"$2"'","positions":[{"path":".pi/kendex/hooks/guard.ts","owns":"file"},{"path":".pi/settings.json","owns":"keys","foreign":"'"$1"'"}]},
{"scope":"project","root":"/r","kind":"shim","name":"CLAUDE.md","harness":"claude","state":"ok","positions":[{"path":"CLAUDE.md","owns":"file"}]}'
  if [ -z "${4:-}" ]; then
    rows="$rows"',
{"scope":"project","root":"/r","kind":"record","name":".kendex-lock.json","state":"ok","positions":[{"path":".kendex-lock.json","owns":"file"}]},
{"scope":"project","root":"/r","kind":"inventory","name":".kendex-generated.json","state":"ok","positions":[{"path":".kendex-generated.json","owns":"file"}]}'
  fi
  printf '{"version":1,"clean":%s,"checked":3,"failed":%s,"rows":[%s]}\n' \
    "$([ "$3" -eq 0 ] && echo true || echo false)" "$3" "$rows"
}

# clean: the document a passing run prints. foreign-changed and
# foreign-unknown: the same run, the rest of the registry file moved, or not
# judged. hook-failed: the same run with the hook row failing, which exits 1
# as a real verify does. dirty: a failing verdict with no row to read. empty:
# the run that checked nothing, which exits 0 and proves nothing. human: the
# rows and counts verify prints for a person, on stdout, as a kendex without
# the document would answer. other-version: a document this script does not
# read. no-bookkeeping: the passing run without the record and inventory rows,
# so a bookkeeping diff has no position to be owned from. owned: the passing
# run whose base record owned the retired agent file and the skill tree
# whole. owned-elsewhere: the same run whose base record names neither: a
# sibling file, a tree whose name is a prefix of the skill's, and the skill's
# own path as a file. retired-registry: the passing run with no hook row,
# whose base record owned the agent and the skill and, as kendex never
# records one, not the shared registry file.
owned_by_base='[{"path":".agents/skills/orch","owns":"tree"},{"path":".codex/agents/rust.md","owns":"file"}]'
set_verifier() { # MODE
  echo supported >"$KENDEX_STUB_HELP"
  : >"$KENDEX_STUB_HELP_CALLS"
  : >"$KENDEX_STUB_CALLS"
  : >"$KENDEX_STUB_TREES"
  : >"$KENDEX_STUB_SAYS"
  case "$1" in
    clean) echo 0 >"$KENDEX_STUB_STATUS"
      document unchanged ok 0 >"$KENDEX_STUB_LEDGER" ;;
    retired-registry) echo 0 >"$KENDEX_STUB_STATUS"
      document unchanged ok 0 | jq --argjson owned "$owned_by_base" \
        '.rows |= map(select(.kind != "hook")) | .base_owned = $owned' >"$KENDEX_STUB_LEDGER" ;;
    owned) echo 0 >"$KENDEX_STUB_STATUS"
      document unchanged ok 0 | jq --argjson owned "$owned_by_base" '.base_owned = $owned' \
        >"$KENDEX_STUB_LEDGER" ;;
    owned-elsewhere) echo 0 >"$KENDEX_STUB_STATUS"
      document unchanged ok 0 | jq '.base_owned = [{"path":".agents/skills/orc","owns":"tree"},
        {"path":".agents/skills/orch","owns":"file"},{"path":".codex/agents/rust.md.bak","owns":"file"}]' \
        >"$KENDEX_STUB_LEDGER" ;;
    foreign-changed) echo 0 >"$KENDEX_STUB_STATUS"
      document changed ok 0 >"$KENDEX_STUB_LEDGER" ;;
    foreign-unknown) echo 0 >"$KENDEX_STUB_STATUS"
      document unknown ok 0 >"$KENDEX_STUB_LEDGER" ;;
    hook-failed) echo 1 >"$KENDEX_STUB_STATUS"
      document unchanged failed 1 >"$KENDEX_STUB_LEDGER" ;;
    no-bookkeeping) echo 0 >"$KENDEX_STUB_STATUS"
      document unchanged ok 0 without >"$KENDEX_STUB_LEDGER" ;;
    dirty) echo 1 >"$KENDEX_STUB_STATUS"
      echo '{"version":1,"clean":false,"checked":152,"failed":29,"rows":[]}' >"$KENDEX_STUB_LEDGER" ;;
    empty) echo 0 >"$KENDEX_STUB_STATUS"
      echo '{"version":1,"clean":true,"checked":0,"failed":0,"rows":[]}' >"$KENDEX_STUB_LEDGER" ;;
    human) echo 0 >"$KENDEX_STUB_STATUS"
      printf '%s\n' '✓ skill orch [claude]' '✓ shim CLAUDE.md [claude]' \
        '  1 checked, 1 OK, 0 failed' >"$KENDEX_STUB_LEDGER" ;;
    other-version) echo 0 >"$KENDEX_STUB_STATUS"
      echo '{"version":2,"clean":true,"checked":3,"failed":0,"rows":[]}' >"$KENDEX_STUB_LEDGER" ;;
    *) echo "unknown verifier mode $1" >&2; exit 1 ;;
  esac
}
set_verifier clean

# A PATH with every directory that holds a kendex dropped, so the row that
# proves the fail-closed answer is not decided by the developer's own install.
no_kendex_path=""
while IFS= read -r dir; do
  [ -n "$dir" ] || continue
  [ ! -x "$dir/kendex" ] || continue
  no_kendex_path="${no_kendex_path:+$no_kendex_path:}$dir"
done <<<"$(printf '%s' "$PATH" | tr ':' '\n')"

reset_case() {
  git -C "$repo" checkout -q -B case "$base"
  git -C "$repo" clean -qfd
}


# The first line alone: a wiring error's key/value line, ahead of its English.
# Cut in the shell rather than piped into head, which stops reading while its
# producer still writes.
first_line() { printf '%s' "${1%%$'\n'*}"; }

# LINES lines of content under PATH, so a row names the size it means, or a
# few NUL bytes where COUNT is `binary`, which git's numstat counts as `-`.
write_lines() { # REPO PATH COUNT|binary
  local n=0
  mkdir -p "$1/$(dirname "$2")"
  if [ "$3" = binary ]; then
    printf 'bin\000ary\000' >>"$1/$2"
    return
  fi
  while [ "$n" -lt "$3" ]; do
    n=$((n + 1))
    printf 'line %d\n' "$n" >>"$1/$2"
  done
}

# Orch validation writes its snapshot to a redirected store. The verifier
# drops both Git redirects, so the proof checkout must borrow both stores.
(
  render_path=.agents/skills/orch/app.ts
  redirect_source="$(new_repo redirect-source)"
  commit_paths "$redirect_source" baseline "$render_path"
  redirect_clone="$SANDBOX/redirect-clone"
  git clone -q --no-local -c gc.auto=0 -c maintenance.auto=false "$redirect_source" "$redirect_clone"
  git -C "$redirect_clone" remote remove origin
  REDIRECT_BASE="$(git -C "$redirect_clone" rev-parse HEAD)"
  REDIRECT_BLOB="$(git -C "$redirect_clone" rev-parse "HEAD:$render_path")"
  export REDIRECT_BASE REDIRECT_BLOB
  own_objects="$(git -C "$redirect_clone" rev-parse --path-format=absolute --git-path objects)"
  mkdir -p "$SANDBOX/snapshot-objects" "$SANDBOX/redirect-verifier"
  export GIT_OBJECT_DIRECTORY="$SANDBOX/snapshot-objects" GIT_ALTERNATE_OBJECT_DIRECTORIES="$own_objects"
  write_lines "$redirect_clone" "$render_path" 2
  git -C "$redirect_clone" add -- "$render_path"
  snapshot_tree="$(git -C "$redirect_clone" write-tree)"
  snapshot="$(git -C "$redirect_clone" -c user.name='change-scope tests' \
    -c user.email=change-scope@example.invalid commit-tree "$snapshot_tree" -p "$REDIRECT_BASE" -m snapshot)"
  export REDIRECT_VERIFIER="$stub_bin/kendex" REDIRECT_READS="$SANDBOX/redirect-reads"
  cat >"$SANDBOX/redirect-verifier/kendex" <<'STUB'
#!/usr/bin/env bash
unset GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
if [[ " $* " == *" --base $REDIRECT_BASE --at-record "* ]]; then
  base_type="$(git cat-file -t "$REDIRECT_BASE" 2>/dev/null)" || base_type=unreadable
  blob_type="$(git cat-file -t "$REDIRECT_BLOB" 2>/dev/null)" || blob_type=unreadable
  printf 'base=%s blob=%s\n' "$base_type" "$blob_type" >"$REDIRECT_READS" || exit 1
  [ "$base_type $blob_type" = 'commit blob' ] || exit 1
fi
exec "$REDIRECT_VERIFIER" "$@"
STUB
  chmod +x "$SANDBOX/redirect-verifier/kendex"
  out="$(PATH="$SANDBOX/redirect-verifier:$PATH" "$CHANGE_SCOPE" --repo "$redirect_clone" \
    --event pull_request --base "$REDIRECT_BASE" --head "$snapshot" 2>"$SANDBOX/redirect-err")"
  reads="$(cat "$REDIRECT_READS")"
  assert_eq 'a verifier without object redirects reads the base and proves a render' \
    'base=commit blob=blob change_class=render' "$reads $out"
  [ "$FAIL" -eq 0 ] || { cat "$SANDBOX/redirect-err" >&2; exit 1; }
)

# Hosted lanes use blob:none clones. The source store retains missing blobs;
# the proof checkout must fetch into its own object store instead.
reset_case
set_verifier clean
write_lines "$repo" .agents/skills/orch/app.ts 2
git -C "$repo" add -A
git -C "$repo" commit -q -m 'render in a partial clone'
git -C "$repo" config uploadpack.allowFilter true
git -C "$repo" config uploadpack.allowAnySHA1InWant true
partial="$SANDBOX/partial"
git clone -q --no-checkout --filter=blob:none "file://$repo" "$partial"
git -C "$partial" config gc.auto 0
git -C "$partial" config maintenance.auto false
git -C "$partial" checkout -q --detach "$base"
while IFS='|' read -r label remote_url; do
  git -C "$partial" remote set-url origin "$remote_url"
  missing="$(git -C "$partial" rev-list --objects --missing=print case)"
  assert_eq "$label partial clone has a missing head blob before classification" true \
    "$(grep -Eq '^\?' <<<"$missing" && echo true || echo false)"
  PATH="$stub_bin:$PATH" assert_class "$label partial clone fetches missing blobs privately" render \
    --repo "$partial" --event pull_request --base "$base" --head case
  assert_eq "$label partial clone working tree stays at its original commit" "$base" \
    "$(git -C "$partial" rev-parse HEAD)"
  assert_eq "$label partial clone keeps its remote URL" "$remote_url" \
    "$(git -C "$partial" remote get-url origin)"
  missing="$(git -C "$partial" rev-list --objects --missing=print case)"
  assert_eq "$label partial clone still lacks the head blob after classification" true \
    "$(grep -Eq '^\?' <<<"$missing" && echo true || echo false)"
done <<URLS
file URL|file://$repo
absolute path|$repo
relative path|../change-scope
explicit local path|./../change-scope
URLS
relative_mutant="$(mutant partial-relative-url lib/change-scope.sh \
  '                value="$remote_base/$value" ;;' \
  '                : ;;')"
relative_err="$(PATH="$stub_bin:$PATH" "$relative_mutant" --repo "$partial" \
  --event pull_request --base "$base" --head case 2>&1 >/dev/null)"
assert_eq 'control: copying a relative URL without its base cannot check out the head' true \
  "$(grep -Eq '^class: class=standard measured=false cause=head-checkout-failed head=' <<<"$relative_err" && echo true || echo false)"
git -C "$partial" remote set-url origin ../missing-remote
partial_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$partial" \
  --event pull_request --base "$base" --head case 2>&1 >/dev/null)"
assert_eq 'an unavailable relative remote still refuses the head checkout' true \
  "$(grep -Eq '^class: class=standard measured=false cause=head-checkout-failed head=' <<<"$partial_err" && echo true || echo false)"
git -C "$partial" remote set-url origin ../change-scope
assert_eq 'the judged clone can fetch the missing blob with its relative remote' \
  $'line 1\nline 2' "$(git -C "$partial" show case:.agents/skills/orch/app.ts)"
assert_eq 'native relative fetch keeps the judged working tree at its original commit' "$base" \
  "$(git -C "$partial" rev-parse HEAD)"

# A size read a blobless clone cannot finish names the blobs it lacks: those
# of the three-dot range's changed paths, both sides, never a blob of the
# base's later commits, one it already holds, or a submodule's commit. The
# remote answers, but lacks the added file's blob, so the read's one lazy
# fetch fails and the probe's own reads must fetch none of the others.
blobless="$(new_repo change-scope-blobless)"
git -C "$blobless" config uploadpack.allowFilter true
git -C "$blobless" config uploadpack.allowAnySHA1InWant true
printf 'k0\n' >"$blobless/kept"
printf 'c0\n' >"$blobless/changed"
printf 'g0\n' >"$blobless/gone"
git -C "$blobless" add -A
git -C "$blobless" commit -q -m fork
blobless_fork="$(git -C "$blobless" rev-parse HEAD)"
git -C "$blobless" checkout -q -b pr
printf 'c1\n' >"$blobless/changed"
printf 'a1\n' >"$blobless/added"
git -C "$blobless" rm -q gone
git -C "$blobless" add -A
git -C "$blobless" update-index --add --cacheinfo "160000,5555555555555555555555555555555555555555,sub"
git -C "$blobless" commit -q -m head
blobless_head="$(git -C "$blobless" rev-parse HEAD)"
git -C "$blobless" checkout -q main
printf 'k1\n' >"$blobless/kept"
git -C "$blobless" commit -q -am base
blobless_base="$(git -C "$blobless" rev-parse HEAD)"
blobless_absent="$(git -C "$blobless" rev-parse "$blobless_head:added"),$(git -C "$blobless" rev-parse "$blobless_head:changed"),$(git -C "$blobless" rev-parse "$blobless_fork:gone")"
blobless_clone="$SANDBOX/blobless-clone"
git clone -q --no-checkout --filter=blob:none --no-single-branch "file://$blobless" "$blobless_clone"
git -C "$blobless_clone" config gc.auto 0
git -C "$blobless_clone" config maintenance.auto false
git -C "$blobless_clone" cat-file -e "$blobless_fork:changed"
blobless_unserved="${blobless_absent%%,*}"
rm -- "$blobless/.git/objects/${blobless_unserved:0:2}/${blobless_unserved:2}"
blobless_err="$("$CHANGE_SCOPE" --repo "$blobless_clone" --event pull_request \
  --base "$blobless_base" --head "$blobless_head" 2>&1 >/dev/null)" || true
blobless_class="$(printf '%s\n' "$blobless_err" | sed -n 's/^class: //p')"
assert_eq 'an unfinished size read is a size failure' true \
  "$(case "$blobless_class" in ('class=standard measured=false cause=size-measurement-failed detail='*) echo true ;; (*) echo false ;; esac)"
assert_eq 'the class line ends with what the clone lacks' "absent=$blobless_absent" "${blobless_class##* }"
blobless_missing="$(git -C "$blobless_clone" rev-list --objects --missing=print "$blobless_head")"
blobless_still=""
for id in ${blobless_absent//,/ }; do
  if grep -qx "?$id" <<<"$blobless_missing"; then blobless_still="$blobless_still,$id"; fi
done
assert_eq 'the probe fetched none of the absent blobs' "$blobless_absent" "${blobless_still#,}"

# The public transport is a local release fixture. The classifier still runs
# its own fetch and release comparison; no ownership operation is stubbed.
release_catalog="$(new_repo released-caller)"
mkdir -p "$release_catalog/refresh/lib"
cp "$TEST_DIR/../../../refresh/lib/caller.py" "$release_catalog/refresh/lib/caller.py"
released_template="$SANDBOX/released-caller.yml"
cp "$TEST_DIR/../../../refresh/kendex-refresh.yml" "$released_template"
cp "$released_template" "$release_catalog/refresh/kendex-refresh.yml"
git -C "$release_catalog" add -A
git -C "$release_catalog" commit -q -m 'released refresh caller'
git -C "$release_catalog" tag v1
release_commit="$(git -C "$release_catalog" rev-parse v1)"
# A version-shaped branch is not a release tag, even with matching bytes.
sed 's|refresh-consumer.yml@v1$|refresh-consumer.yml@v2|' "$released_template" \
  >"$release_catalog/refresh/kendex-refresh.yml"
git -C "$release_catalog" add -A
git -C "$release_catalog" commit -q -m 'unreleased branch caller'
git -C "$release_catalog" branch v2
sed 's|refresh-consumer.yml@v1$|refresh-consumer.yml@v3|' "$released_template" \
  >"$release_catalog/refresh/kendex-refresh.yml"
rm "$release_catalog/refresh/lib/caller.py"
git -C "$release_catalog" add -A
git -C "$release_catalog" commit -q -m 'release without caller module'
git -C "$release_catalog" tag v3
release_bin="$SANDBOX/release-bin"
mkdir -p "$release_bin"
real_git="$(command -v git)"
cat >"$release_bin/git" <<WRAPPER
#!/usr/bin/env bash
set -euo pipefail
args=()
for arg in "\$@"; do
  [ "\$arg" != fetch ] || printf '%s\n' "\$*" >>'$SANDBOX/release-fetches'
  [ "\$arg" != https://github.com/vanillagreencom/kendex.git ] || arg='file://$release_catalog'
  args+=("\$arg")
done
exec '$real_git' "\${args[@]}"
WRAPPER
chmod +x "$release_bin/git"
pythonless_bin="$SANDBOX/pythonless-bin"
mkdir -p "$pythonless_bin"
# Keep the classifier's other tools available while omitting the interpreter.
for tool in awk basename bash cat chmod cmp cp cut dirname env grep jq mkdir mktemp mv rm sed sort tail tr uname wc; do
  ln -s "$(command -v "$tool")" "$pythonless_bin/$tool"
done
caller_rows=0
while IFS='|' read -r label variation help_mode extra expected; do
  caller_rows=$((caller_rows + 1))
  reset_case
  set_verifier clean
  echo "$help_mode" >"$KENDEX_STUB_HELP"
  : >"$SANDBOX/release-fetches"
  mkdir -p "$repo/.github/workflows"
  cp "$released_template" "$repo/.github/workflows/kendex-refresh.yml"
  case "$variation" in
    fleet | neutral | both | legacy | fleet-edited | invalid-secret)
      python3 - "$repo/.github/workflows/kendex-refresh.yml" "$variation" <<'CONFIGURE'
from pathlib import Path
import sys

path = Path(sys.argv[1])
text = path.read_text()
variation = sys.argv[2]
assert text.count("      environment: kendex\n") == 1
if variation in ("neutral", "both"):
    text = text.replace("environment: kendex", "environment: delivery")
else:
    text = text.replace("    with:\n      environment: kendex\n", "")
if variation != "both":
    pair = "FLEET_GH" if variation == "neutral" else "KENDEX"
    for suffix in ("APP_ID", "APP_PRIVATE_KEY"):
        name = pair + "_" + suffix
        line = "      " + name + ": ${{ secrets." + name + " }}\n"
        assert text.count(line) == 1
        text = text.replace(line, "")
if variation == "legacy":
    text = text.replace("    secrets:\n", "    with:\n      app-id-secret-name: FLEET_GH_APP_ID\n      app-private-key-secret-name: FLEET_GH_APP_PRIVATE_KEY\n    secrets:\n      app-id: ${{ secrets.FLEET_GH_APP_ID }}\n      app-private-key: ${{ secrets.FLEET_GH_APP_PRIVATE_KEY }}\n")
elif variation == "fleet-edited":
    assert text.count("cancel-in-progress: false") == 1
    text = text.replace("cancel-in-progress: false", "cancel-in-progress: true")
elif variation == "invalid-secret":
    text = text.replace("secrets.FLEET_GH_APP_ID", "secrets.CUSTOM_APP_ID")
assert text != path.read_text()
path.write_text(text)
CONFIGURE
      ;;
    symlink)
      # A consumer PR can replace its workflow with a link to released bytes.
      rm "$repo/.github/workflows/kendex-refresh.yml"
      MSYS=winsymlinks:nativestrict ln -s "$released_template" \
        "$repo/.github/workflows/kendex-refresh.yml"
      [ -L "$repo/.github/workflows/kendex-refresh.yml" ] || exit 1 ;;
    byte-edited) printf '#' >>"$repo/.github/workflows/kendex-refresh.yml" ;;
    unreleased)
      printf '\n# caller not published at its pin\n' >>"$repo/.github/workflows/kendex-refresh.yml" ;;
    unavailable)
      sed 's|refresh-consumer.yml@v1$|refresh-consumer.yml@v999999|' \
        "$repo/.github/workflows/kendex-refresh.yml" >"$SANDBOX/unavailable-caller"
      mv "$SANDBOX/unavailable-caller" "$repo/.github/workflows/kendex-refresh.yml" ;;
    branch-only | commit-pin | missing-module)
      pin=v2
      [ "$variation" != commit-pin ] || pin="$release_commit"
      [ "$variation" != missing-module ] || pin=v3
      sed "s|refresh-consumer.yml@v1$|refresh-consumer.yml@$pin|" "$released_template" \
        >"$repo/.github/workflows/kendex-refresh.yml" ;;
  esac
  if [ -n "$extra" ]; then
    write_lines "$repo" "$extra" 4
    # Legacy engine rows can own these paths without whole bot-output proof.
    jq --arg path "$extra" '.rows += [{"kind":"skill","state":"ok",
      "positions":[{"path":$path,"owns":"file"}]}]' \
      "$KENDEX_STUB_LEDGER" >"$SANDBOX/mixed-ledger"
    mv "$SANDBOX/mixed-ledger" "$KENDEX_STUB_LEDGER"
  fi
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "$label"
  caller_path="$release_bin:$stub_bin:$PATH"
  [ "$variation" != missing-python ] || caller_path="$release_bin:$stub_bin:$pythonless_bin"
  caller_err="$(PATH="$caller_path" "$CHANGE_SCOPE" --repo "$repo" \
    --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
  assert_eq "$label classification" "class=$expected" \
    "$(sed -n 's/^class: \(class=[^ ]*\).*/\1/p' <<<"$caller_err")"
  if [ "$expected" = render ]; then
    want='class=render measured=true cause=renders-match-their-sources'
    assert_eq "$label ownership" "$want" "$(sed -n 's/^class: //p' <<<"$caller_err")"
  elif [ -z "$extra" ]; then
    want='class=standard measured=true cause=render-path-unowned path=.github/workflows/kendex-refresh.yml'
    assert_eq "$label ownership refusal" "$want" "$(sed -n 's/^class: //p' <<<"$caller_err")"
  fi
  [ "$variation" != commit-pin ] ||
    assert_eq "$label grants no release fetch" '' "$(cat "$SANDBOX/release-fetches")"
done <<'CALLERS'
adopted released caller|released|supported||render
adopted released caller with legacy verifier|released|legacy||render
FLEET pair with default environment|fleet|supported|.agents/skills/orch/SKILL.md|render
KENDEX pair with delivery environment|neutral|supported|.agents/skills/orch/SKILL.md|render
both pairs with delivery environment|both|supported|.agents/skills/orch/SKILL.md|render
legacy aliases with FLEET pair|legacy|supported|.agents/skills/orch/SKILL.md|render
FLEET caller with changed concurrency|fleet-edited|supported||standard
caller with invalid secret configuration|invalid-secret|supported||standard
symlink to released caller|symlink|supported||standard
byte-edited caller|byte-edited|supported||standard
unpublished caller bytes|unreleased|supported||standard
unavailable release|unavailable|supported||standard
release without caller module|missing-module|supported||standard
host without Python interpreter|missing-python|supported||standard
version-shaped branch without release tag|branch-only|supported||standard
arbitrary commit pin|commit-pin|supported||standard
caller and engine render with legacy verifier|released|legacy|.agents/skills/orch/SKILL.md|render
caller and copilot output with supporting verifier|released|supported|.github/copilot-instructions.md|render
caller and excluded workflow with legacy verifier|released|legacy|.github/workflows/ci.yml|standard
caller and excluded workflow with supporting verifier|released|supported|.github/workflows/ci.yml|render
CALLERS
require_rows change-scope-released-caller "$caller_rows"

# label | expected | verifier | file:lines pairs
table_rows=0
while IFS='|' read -r label expected verifier files; do
  table_rows=$((table_rows + 1))
  reset_case
  case "$verifier" in absent) : >"$KENDEX_STUB_CALLS" ;; *) set_verifier "$verifier" ;; esac
  for spec in $files; do
    write_lines "$repo" "${spec%:*}" "${spec##*:}"
  done
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "$label"
  case "$verifier" in
    absent) row_path="$no_kendex_path" ;;
    *) row_path="$stub_bin:$PATH" ;;
  esac
  PATH="$row_path" assert_class "$label" "$expected" \
    --repo "$repo" --event pull_request --base "$base" --head HEAD
done <<'CASES'
render-shim-only|render|clean|CLAUDE.md:2
render-agent-and-hook-refresh|render|clean|.claude/agents/rust.md:3 .pi/kendex/hooks/guard.ts:2
render-skill-tree|render|clean|.agents/skills/orch/SKILL.md:4 .agents/skills/orch/app.ts:2
render-registry-changed-only-where-kendex-writes|render|clean|.pi/settings.json:2
render-registry-changed-elsewhere|standard|foreign-changed|.pi/settings.json:2
render-registry-rest-not-judged|standard|foreign-unknown|.pi/settings.json:2
render-hand-edit-under-a-hook|standard|hook-failed|.pi/kendex/hooks/guard.ts:3
render-hand-edit-small|standard|dirty|.agents/skills/orch/app.ts:6
render-hand-edit-large|standard|dirty|.agents/skills/orch/app.ts:400
render-hand-edit-no-verifier|standard|absent|.agents/skills/orch/app.ts:6
render-hand-edit-markdown-keeps-the-render-refusal|standard|dirty|CLAUDE.md:10 .agents/skills/orch/SKILL.md:400
render-markdown-with-no-verifier-keeps-the-render-refusal|standard|absent|.agents/skills/orch/SKILL.md:6
render-verifier-checked-nothing|standard|empty|.agents/skills/orch/app.ts:4
render-verifier-prints-human-rows|standard|human|runtime/agent.conf:2
render-verifier-other-document-version|standard|other-version|runtime/agent.conf:2
render-path-no-passing-position-covers|standard|clean|.cursor/rules/rust.mdc:4
render-inventory-gain|standard|clean|.kendex-generated.json:1
instruction-file-is-trivial|trivial|clean|AGENTS.md:10
settings-beside-product-reads-by-product|micro|clean|kendex.settings.toml:2 runtime/product.ts:2
docs-past-small-is-trivial|trivial|dirty|docs/plans/v2.md:400 docs/guide.md:10
markdown-outside-docs-past-small-is-trivial|trivial|dirty|notes/plan.md:400
micro-at-ceiling|micro|dirty|runtime/product.ts:20
micro-counts-production-not-total|micro|dirty|runtime/product.ts:10 runtime/tests/product.test.sh:200
micro-one-over|small|dirty|runtime/product.ts:21
small-at-ceiling|small|dirty|runtime/product.ts:150
small-one-over|standard|dirty|runtime/product.ts:151
small-two-subsystems|standard|dirty|runtime/product.ts:30 payload/data.conf:30
small-test-path-in-another-subsystem|small|dirty|runtime/product.ts:30 payload/tests/data.conf:30
small-test-path-and-its-render-in-another-subsystem|small|dirty|runtime/product.ts:30 skills/x/tests/data.conf:30 .claude/skills/x/tests/data.conf:30
unpaired-render-root-test|small|dirty|runtime/product.ts:30 .claude/hooks/tests/data.conf:30
small-binary-test-path-in-another-subsystem|small|dirty|runtime/product.ts:30 payload/tests/image.png:binary
render-root-is-one-subsystem|small|dirty|runtime/one.ts:30 .agents/runtime/two.ts:30
excluded-path|standard|dirty|.github/workflows/ci.yml:3
CASES
require_rows change-scope-table "$table_rows"

# Released kendex 1.12.1 rejects the flag. A post-tag build can report the
# same version and accept it, so these rows vary help with one stub version.
# Legacy documents provide engine ownership but lift no exclusion outside the
# inventory.
capability_rows=0
while IFS='|' read -r label help_mode layout path expected legacy_owner successor; do
  capability_rows=$((capability_rows + 1))
  proof_layout="$SANDBOX/capability-$capability_rows"
  plant_layout "$proof_layout" "$layout" >/dev/null
  reset_case
  set_verifier clean
  echo "$help_mode" >"$KENDEX_STUB_HELP"
  jq '.rows += [{"kind":"bot-instructions","state":"ok","positions":[{"path":".github/workflows/ci.yml","owns":"file"}]}]' \
    "$KENDEX_STUB_LEDGER" >"$SANDBOX/bot-ledger"
  mv "$SANDBOX/bot-ledger" "$KENDEX_STUB_LEDGER"
  write_lines "$repo" "$path" 4
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "$label"
  PATH="$stub_bin:$PATH" CHANGE_SCOPE="$proof_layout/change-scope/scripts/change-scope" \
    assert_class "$label" "$expected" \
    --repo "$repo" --event pull_request --base "$base" --head HEAD
  assert_eq "$label reads help once" 'verify --help' "$(cat "$KENDEX_STUB_HELP_CALLS")"
  siblings="$proof_layout/change-scope/scripts/../.."
  option=""
  [ -z "$legacy_owner" ] || option=" --bot-instructions-from $siblings/$legacy_owner"
  [ "$successor" = false ] || option="$option --github-repository-settings-from $siblings/github-repository-settings"
  assert_eq "$label passes only supported options" \
    "verify --scope project --json$option --base $base --at-record" \
    "$(cat "$KENDEX_STUB_CALLS")"
done <<'CAPABILITIES'
legacy verifier proves an engine render|legacy|review-settings|.agents/skills/orch/SKILL.md|render||false
supporting verifier proves an engine render|supported|review-settings|.agents/skills/orch/SKILL.md|render|github-repository-settings|false
legacy verifier grants no excluded bot ownership|legacy|review-settings|.github/workflows/ci.yml|standard||false
supporting verifier proves an excluded bot render|supported|review-settings|.github/workflows/ci.yml|render|github-repository-settings|false
a predecessor alone grants no excluded bot ownership|both|predecessor|.github/workflows/ci.yml|standard||false
successor inner launcher takes precedence over the predecessor|both|both|.github/workflows/ci.yml|render|github-repository-settings|true
no trusted sibling grants no excluded bot ownership|both||.github/workflows/ci.yml|standard||false
unavailable help keeps the legacy engine proof|unavailable|review-settings|.agents/skills/orch/SKILL.md|render||false
unavailable help grants no excluded bot ownership|unavailable|review-settings|.github/workflows/ci.yml|standard||false
CAPABILITIES
require_rows change-scope-verifier-capability "$capability_rows"

# A refresh can add a package file to the inventory. The inventory is input,
# not provenance: verify must pass and own the gained path and inventory.
gain_rows=0
while IFS='|' read -r label expected verifier gained; do
  gain_rows=$((gain_rows + 1))
  reset_case
  set_verifier "$verifier"
  write_lines "$repo" "$gained" 2
  jq --arg path "$gained" '. + [$path] | sort' "$repo/.kendex-generated.json" >"$SANDBOX/gain-inventory"
  mv "$SANDBOX/gain-inventory" "$repo/.kendex-generated.json"
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "$label"
  PATH="$stub_bin:$PATH" assert_class "$label" "$expected" \
    --repo "$repo" --event pull_request --base "$base" --head HEAD
done <<'GAINS'
a refresh adding a verified package file|render|clean|.agents/skills/orch/scripts/added.sh
a gained rendered file whose verify fails|standard|dirty|.agents/skills/orch/scripts/added.sh
a gained file with no passing position|standard|clean|runtime/gained.ts
a gain whose inventory has no passing position|standard|no-bookkeeping|.agents/skills/orch/scripts/added.sh
GAINS
require_rows change-scope-gain "$gain_rows"

# Consumer refresh gains inventory paths beside bot outputs that verify does
# not own. Completed ownership decisions select full checks, not a read stop.
gain_ownership_rows=0
while IFS='|' read -r label verifier path cause; do
  gain_ownership_rows=$((gain_ownership_rows + 1))
  reset_case
  set_verifier "$verifier"
  gained=.agents/skills/orch/scripts/added.sh
  write_lines "$repo" "$gained" 2
  write_lines "$repo" "$path" 2
  jq --arg path "$gained" '. + [$path] | sort' "$repo/.kendex-generated.json" >"$SANDBOX/gain-inventory"
  mv "$SANDBOX/gain-inventory" "$repo/.kendex-generated.json"
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "$label"
  gain_err=$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
    --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)
  assert_eq "$label" "class: class=standard measured=true cause=$cause" \
    "$(sed -n '/^class: /p' <<<"$gain_err")"
  assert_eq "$label reaches the inventory gain proof" \
    'harness-note: cause=generated-ownership-gain' \
    "$(sed -n '/^harness-note: /p' <<<"$gain_err")"
done <<'GAIN_OWNERSHIP'
a gained render beside unowned bot instructions|clean|.github/copilot-instructions.md|render-path-unowned path=.github/copilot-instructions.md
a gained render beside a changed shared file|foreign-changed|.pi/settings.json|render-path-partial path=.pi/settings.json foreign=changed
a gained render beside an unknown shared file|foreign-unknown|.pi/settings.json|render-path-partial path=.pi/settings.json foreign=unknown
GAIN_OWNERSHIP
require_rows change-scope-gain-ownership "$gain_ownership_rows"

# Refresh retires whole artifacts and shared registrations. Neither inventory
# absence nor a surviving head tree can authorize a deletion: the base
# record's whole positions, verify's `base_owned`, must name the path as a
# file or hold it under a tree. A retirement they do not name, or a document
# without them, whose every read came in, and beside which no other changed
# path is refused, is standard by rule, so measured; a deletion the head
# inventory still names or a partially owned registry is also standard by
# rule. A failed verify stays unmeasured.
removed_repo=$(new_repo removed-render)
commit_paths "$removed_repo" 'recorded renders' .codex/agents/rust.md .agents/skills/orch/app.ts .cursor/rules/rust.mdc
# Hook registration removal preserves unrelated user settings in this file.
mkdir -p "$removed_repo/.pi"
printf '{"userGuard":"keep"}\n' >"$removed_repo/.pi/settings.json"
git -C "$removed_repo" add .pi/settings.json
git -C "$removed_repo" commit -q -m 'a shared registry with user settings'
removed_base=$(git -C "$removed_repo" rev-parse HEAD)
# label | paths removed and dropped from the head inventory | paths removed and
# kept in it | paths edited | verifier | class | measured | refusal after
# `cause=`, `-` where the cause is the verifier's own. A path list is
# space-separated, `-` for none.
cat >"$SANDBOX/removals" <<'REMOVALS'
retired render the base record owned whole|.codex/agents/rust.md|-|-|owned|render|true|renders-match-their-sources
retired file under a skill tree the base record owned|.agents/skills/orch/app.ts|-|-|owned|render|true|renders-match-their-sources
retired render the base record does not name|.codex/agents/rust.md|-|-|owned-elsewhere|standard|true|render-retirement-unproved path=.codex/agents/rust.md
retired file under no tree the base record names|.agents/skills/orch/app.ts|-|-|owned-elsewhere|standard|true|render-retirement-unproved path=.agents/skills/orch/app.ts
retired shared registry still holds user settings|.pi/settings.json|-|-|retired-registry|standard|true|render-retirement-unproved path=.pi/settings.json
retired render under a kendex with no base ownership|.codex/agents/rust.md|-|-|clean|standard|true|render-retirement-unproved path=.codex/agents/rust.md
a deletion still named in the head inventory|-|.cursor/rules/rust.mdc|-|clean|standard|true|render-path-unowned path=.cursor/rules/rust.mdc
a deletion under a tree still named in the head inventory|-|.agents/skills/orch/app.ts|-|clean|standard|true|render-path-unowned path=.agents/skills/orch/app.ts
verify refuses an unsanctioned deletion|.codex/agents/rust.md|-|-|dirty|standard|false|-
a retirement ahead of a registry edit whose rest moved|.codex/agents/rust.md|-|.pi/settings.json|foreign-changed|standard|true|render-path-partial path=.pi/settings.json foreign=changed
a retirement ahead of a deletion still named in the head inventory|.agents/skills/orch/app.ts|.codex/agents/rust.md|-|clean|standard|true|render-path-unowned path=.codex/agents/rust.md
REMOVALS

# Every removal row, one `LABEL<TAB>WANT<TAB>GOT` line each.
# errexit does not reach a function run inside a substitution, so each step
# checks its own status.
removal_rows() {
  local label retired kept edited verifier class measured cause path out status line want
  while IFS='|' read -r label retired kept edited verifier class measured cause; do
    git -C "$removed_repo" checkout -q -B removal "$removed_base" || return
    for path in $retired $kept; do
      [ "$path" = - ] || rm -- "$removed_repo/$path" || return
    done
    for path in $retired; do
      [ "$path" != - ] || continue
      jq --arg path "$path" 'map(select(. != $path))' "$removed_repo/.kendex-generated.json" \
        >"$SANDBOX/removed-inventory" || return
      mv -- "$SANDBOX/removed-inventory" "$removed_repo/.kendex-generated.json" || return
    done
    for path in $edited; do
      [ "$path" = - ] || printf 'a hand edit\n' >>"$removed_repo/$path" || return
    done
    git -C "$removed_repo" add -A || return
    git -C "$removed_repo" commit -q -m "$label" || return
    set_verifier "$verifier"
    if out=$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$removed_repo" --event pull_request \
      --base "$removed_base" --head HEAD 2>"$SANDBOX/removal-err"); then
      status=0
    else
      status=$?
    fi
    line=$(sed -n 's/^class: //p' "$SANDBOX/removal-err") || return
    want="change_class=$class exit 0 class=$class measured=$measured cause=$cause"
    if [ "$cause" = - ]; then
      want="change_class=$class exit 0 class=$class measured=$measured"
      line="${line%% cause=*}"
    fi
    printf '%s\t%s\t%s\n' "$label" "$want" "$out exit $status $line"
  done <"$SANDBOX/removals"
}
removals_out=$(removal_rows)
removed_rows=0
while IFS=$'\t' read -r label want got; do
  removed_rows=$((removed_rows + 1))
  assert_eq "$label" "$want" "$got"
done <<<"$removals_out"
require_rows change-scope-removals "$removed_rows"

# `standard` is two answers in one word, and `measured=` is the only thing
# that separates them. Both shapes, from the same fixtures the table above
# uses: a rule that names standard as its verdict, and the fallback taken when
# the render proof did not come in. A consumer reads this marker instead of
# keeping a list of the causes on either side.
marker_rows=0
while IFS='|' read -r label want verifier files; do
  marker_rows=$((marker_rows + 1))
  reset_case
  set_verifier "$verifier"
  for spec in $files; do
    write_lines "$repo" "${spec%:*}" "${spec##*:}"
  done
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "$label"
  marker_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
    --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
  assert_eq "$label" "measured=$want" \
    "$(printf '%s\n' "$marker_err" | sed -n 's/^class: class=standard \(measured=[a-z]*\) .*/\1/p')"
done <<'MARKERS'
a registry file is standard by rule, and says it was measured|true|clean|.claude/settings.json:2 runtime/product.ts:2
a path the narrow list excludes is standard by rule too|true|dirty|.github/workflows/ci.yml:3
production past the small ceiling is standard by rule|true|dirty|runtime/product.ts:151
two subsystems is standard by rule|true|dirty|runtime/product.ts:30 payload/data.conf:30
a hand edit the render proof refuses is the fallback, not a rule|false|dirty|.agents/skills/orch/app.ts:400
MARKERS
require_rows change-scope-marker "$marker_rows"

# A generated path no passing row's position covers owns nothing, and the
# class is refused by that path's name so an operator reading the log sees
# which file cost the waiver. The run is asked with `--json` and with the base
# harness-only resolved, which for a pull request is the merge base.
reset_case
set_verifier clean
write_lines "$repo" .cursor/rules/rust.mdc 4
git -C "$repo" add -A
git -C "$repo" commit -q -m "a rendered rule no row places"
unowned_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a path no passing position covers is owned by nobody" \
  "class=standard measured=true cause=render-path-unowned path=.cursor/rules/rust.mdc" \
  "$(printf '%s\n' "$unowned_err" | sed -n 's/^class: //p')"
assert_eq "and the refused run still says how many positions it weighed" \
  "render-coverage: named=7" \
  "$(printf '%s\n' "$unowned_err" | grep '^render-coverage: ')"
assert_eq "the verifier is asked for its document against the range's base, at the record's commits" \
  "verify --scope project --json --bot-instructions-from $(dirname "$CHANGE_SCOPE")/../../github-repository-settings --base $(git -C "$repo" merge-base "$base" HEAD) --at-record" \
  "$(cat "$KENDEX_STUB_CALLS")"

# A registry file kendex writes keys in is owned only where the row that
# prints it says the rest of the file is as the base held it; a rest that
# moved, or one the run could not judge, refuses the class naming the file
# and what the run said.
reset_case
set_verifier foreign-changed
printf '%s\n' '✓ hook guard [pi]: a row for the reader' >"$KENDEX_STUB_SAYS"
write_lines "$repo" .pi/settings.json 2
git -C "$repo" add -A
git -C "$repo" commit -q -m "a registry file changed outside kendex's keys"
partial_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a registry file changed outside kendex's keys is refused by name" \
  "class=standard measured=true cause=render-path-partial path=.pi/settings.json foreign=changed" \
  "$(printf '%s\n' "$partial_err" | sed -n 's/^class: //p')"
# The refusal carries what the run said around the path: verify's own rows,
# and every position printed under the same top-level directory.
assert_eq "and the refusal carries verify's own rows" "1" \
  "$(grep -c 'a row for the reader' <<<"$partial_err")"
assert_eq "and names the positions printed beside the refused path" \
  "render-position: owns=file foreign=- path=.pi/kendex/hooks/guard.ts
render-position: owns=keys foreign=changed path=.pi/settings.json" \
  "$(printf '%s\n' "$partial_err" | grep '^render-position: ')"

# The class the render rows read from stdout is granted for one reason, and
# the table above cannot see which: `render` on stdout reads the same whatever
# cleared the proof. This row pins the cause beside it.
reset_case
set_verifier clean
write_lines "$repo" CLAUDE.md 2
git -C "$repo" add -A
git -C "$repo" commit -q -m "a shim row that owns the whole file"
shim_only_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "the shim-only render names the proof it cleared" \
  "class: class=render measured=true cause=renders-match-their-sources" \
  "$(printf '%s\n' "$shim_only_err" | grep '^class: ')"

# The Gemini settings file is a generated path AND a configuration source: the
# shim row kendex prints for it weighs one key of a document whose other keys
# decide what that harness runs. It is refused ahead of every render.
reset_case
set_verifier clean
write_lines "$repo" .gemini/settings.json 2
git -C "$repo" add -A
git -C "$repo" commit -q -m "a key added to the gemini settings"
gemini_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "the gemini settings file is a configuration source" \
  "cause=configuration-source path=.gemini/settings.json glob=.gemini/settings.json" \
  "$(printf '%s\n' "$gemini_err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"

# A composite action under .github/actions/ publishes the class a workflow
# gates its lanes on, so a change to one is refused the narrow classes by the
# same list that refuses a workflow: a pull request must not select its own
# battery through the wrapper that reports its class.
reset_case
set_verifier dirty
write_lines "$repo" .github/actions/change-class/classify 3
git -C "$repo" add -A
git -C "$repo" commit -q -m "a composite action's script edited"
action_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a composite action path is an excluded path" \
  "cause=excluded-path path=.github/actions/change-class/classify glob=.github/actions/*" \
  "$(printf '%s\n' "$action_err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"

# Ownership is read off rows in state ok alone: the same positions under a
# failing row own nothing. A verify with a failing row closes non-zero, so
# the refusal is the verdict's, ahead of any path being looked at.
reset_case
set_verifier hook-failed
write_lines "$repo" .pi/kendex/hooks/guard.ts 2
git -C "$repo" add -A
git -C "$repo" commit -q -m "a render under a failing row"
failing_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a failing row's positions own nothing" \
  "cause=verify-refused verifier=path version=0.0.0-stub" \
  "$(printf '%s\n' "$failing_err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"

# A kendex that prints its rows for a person rather than the document, or a
# document of another version, is refused rather than read by guesswork: the
# document's version is the whole contract.
reset_case
set_verifier human
write_lines "$repo" runtime/agent.conf 2
git -C "$repo" add -A
git -C "$repo" commit -q -m "a verifier without the document"
human_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a verifier printing human rows is not read" \
  "cause=verify-document-unreadable version=none" \
  "$(printf '%s\n' "$human_err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"
set_verifier other-version
version_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a document of another version is not read" \
  "cause=verify-document-unreadable version=2" \
  "$(printf '%s\n' "$version_err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"

# A file a harness executes as configuration is production, whatever its size
# and whoever wrote it: its keys name the hooks that run and the MCP servers
# that may be started. Each row below changes one registry file beside a
# product file small enough to be micro on its own, so a path that stopped
# matching would answer micro and the waiver would follow the size instead of
# the file. The set is the project-scope structured surfaces the harness
# adapters under crates/core/src/harness name. Beside a product file the
# diff never reaches the render proof, so the refusal here is the one below
# that branch; the registry rows above are where the proof owns such a file.
registry_row_count=0
while IFS= read -r registry_path; do
  registry_row_count=$((registry_row_count + 1))
  reset_case
  set_verifier dirty
  write_lines "$repo" "$registry_path" 2
  write_lines "$repo" runtime/product.ts 2
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "a harness registry file beside a product file"
  registry_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
    --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
  assert_eq "$registry_path is a configuration source" \
    "cause=configuration-source path=$registry_path glob=$registry_path" \
    "$(printf '%s\n' "$registry_err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"
done <<'REGISTRIES'
.claude/settings.json
.claude/settings.local.json
.mcp.json
.codex/config.toml
.codex/hooks.json
.cursor/hooks.json
.cursor/mcp.json
.agents/hooks.json
.agents/mcp_config.json
.github/copilot/settings.json
.github/copilot/settings.local.json
.github/mcp.json
.pi/settings.json
.pi/kendex/hooks.json
opencode.json
opencode.jsonc
REGISTRIES
require_rows change-scope-registry-sources "$registry_row_count"

# Copilot's hook registry is one file per hook, named for the hook, so the
# glob is what the refusal carries and a concrete file is what a diff holds.
reset_case
set_verifier dirty
write_lines "$repo" .github/hooks/guard.json 2
write_lines "$repo" runtime/product.ts 2
git -C "$repo" add -A
git -C "$repo" commit -q -m "a copilot hook registry beside a product file"
copilot_hook_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a copilot hook registry file is a configuration source" \
  "cause=configuration-source path=.github/hooks/guard.json glob=.github/hooks/*.json" \
  "$(printf '%s\n' "$copilot_hook_err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"

# The settings reader is protected by the shared path rules. An ordinary
# runtime script outside those paths keeps the class its size earns.
boundary_rows=0
while IFS='|' read -r boundary_path boundary_line; do
  boundary_rows=$((boundary_rows + 1))
  reset_case
  set_verifier dirty
  write_lines "$repo" "$boundary_path" 2
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "an edit to a measurement dependency"
  boundary_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
    --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
  assert_eq "$boundary_path answers ${boundary_line%% *}" "class: $boundary_line" \
    "$(printf '%s\n' "$boundary_err" | grep '^class: ')"
done <<'BOUNDARY'
skills/change-scope/scripts/lib/kendex-env.sh|class=standard measured=true cause=excluded-path path=skills/change-scope/scripts/lib/kendex-env.sh glob=*skills/change-scope/scripts/lib/kendex-env.sh
skills/orch/scripts/lib/kendex-env.sh|class=standard measured=true cause=excluded-path path=skills/orch/scripts/lib/kendex-env.sh glob=*skills/orch/scripts/lib/kendex-env.sh
skills/linear/scripts/linear.sh|class=micro measured=true cause=production-within-micro production=2
BOUNDARY
require_rows change-scope-boundary "$boundary_rows"

# The excluded list refuses before the allowlist is consulted, so a repository
# that allowlists everything still cannot buy a narrow class for a gate file.
reset_case
set_verifier dirty
write_lines "$repo" .github/workflows/ci.yml 3
git -C "$repo" add -A
git -C "$repo" commit -q -m "allowlisted gate file"
PATH="$stub_bin:$PATH" HARNESS_CI_TRIVIAL_PATHS='*' \
  assert_class "an allowlist cannot reach an excluded path" standard \
  --repo "$repo" --event pull_request --base "$base" --head HEAD

# A generated Markdown edit beside README.md needs the verifier's proof
# for the render. README.md belongs to the consumer, outside that proof.
reset_case
commit_paths "$repo" "a tracked skill render" .agents/skills/orch/SKILL.md
mixed_base="$(git -C "$repo" rev-parse HEAD)"
write_lines "$repo" .agents/skills/orch/SKILL.md 2
write_lines "$repo" README.md 1
git -C "$repo" add -A
git -C "$repo" commit -q -m "a render beside a README edit"
while IFS='|' read -r verifier expected; do
  set_verifier "$verifier"
  mixed_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
    --event pull_request --base "$mixed_base" --head HEAD 2>&1 >/dev/null)"
  assert_eq "a mixed Markdown range under $verifier render verification" \
    "$expected" "$(sed -n 's/^class: //p' <<<"$mixed_err")"
done <<'MIXED_RENDER_ROWS'
dirty|class=standard measured=false cause=verify-refused verifier=path version=0.0.0-stub
clean|class=trivial measured=true cause=documentation-paths lines=3
MIXED_RENDER_ROWS

# KEN-6056 emits record-trails with matching installation rows. Its newer
# verifier can waive that verdict alone, leaving verify's exit authoritative.
reset_case
commit_paths "$repo" 'source, tracked skill render, and README' skills/orch/SKILL.md .agents/skills/orch/SKILL.md README.md
skill_base="$(git -C "$repo" rev-parse HEAD)"
commit_paths "$repo" 'Markdown edit in the skill and its render' skills/orch/SKILL.md .agents/skills/orch/SKILL.md
git -C "$repo" branch skill-markdown
commit_paths "$repo" 'an unrelated README edit' README.md
while IFS='|' read -r label head capability failure want_flag want_proof want_class; do
  set_verifier clean
  printf '%s\n' "$capability" >"$KENDEX_STUB_HELP"
  case "$failure" in
    clean) echo 0 ;;
    record-trails) echo record-trails ;;
    *) echo 1 ;;
  esac >"$KENDEX_STUB_STATUS"
  document unchanged ok 0 | jq --arg failure "$failure" '
    if $failure == "clean" then .
    elif $failure == "byte-mismatch" then
      .clean = false |
      .failed = 1
      | .rows |= map(if .kind == "skill" then .state = "failed" else . end)
    else
      .clean = false | .rows |= map(if .kind == "record" then .state = "record-trails" else . end)
    end' >"$KENDEX_STUB_LEDGER"
  skill_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
    --event merge_group --base "$skill_base" --head "$head" 2>&1 >/dev/null)"
  skill_class="$(sed -n '$s/^class: //p' <<<"$skill_err")"
  assert_eq "$label classification" "$want_class" "${skill_class% skill-markdown-render-proof=true}"
  assert_eq "$label mixed render proof" "$want_proof" \
    "$(sed -n '$s/^class: class=trivial measured=true .* skill-markdown-render-proof=\(true\)$/\1/p' <<<"$skill_err")"
  assert_eq "$label switch" "$want_flag" \
    "$(grep -qF -- '--allow-record-trails' "$KENDEX_STUB_CALLS" && echo true || echo false)"
done <<'SKILL_RECORD_ROWS'
matching skill Markdown with a trailing record|skill-markdown|record-trails|record-trails|true|true|class=trivial measured=true cause=documentation-paths lines=1
matching skill Markdown with a current record|skill-markdown|supported|clean|false|true|class=trivial measured=true cause=documentation-paths lines=1
skill Markdown with a render byte mismatch|skill-markdown|record-trails|byte-mismatch|true||class=standard measured=false cause=verify-refused verifier=path version=0.0.0-stub
matching skill Markdown with a setup failure absent from the rows|skill-markdown|record-trails|setup-failure|true||class=standard measured=false cause=verify-refused verifier=path version=0.0.0-stub
matching skill Markdown on a verifier without the switch|skill-markdown|supported|record-trails|false||class=standard measured=false cause=verify-refused verifier=path version=0.0.0-stub
matching skill Markdown beside an unrelated README edit|HEAD|record-trails|record-trails|false||class=standard measured=false cause=verify-refused verifier=path version=0.0.0-stub
matching skill Markdown and unrelated prose with a current record|HEAD|supported|clean|false||class=trivial measured=true cause=documentation-paths lines=2
SKILL_RECORD_ROWS
if [ "${1-}" = --skill-markdown-proof ]; then
  report change-scope
  exit
fi

# A class is never read from an author-writable field. The branch name and the
# label say render; the diff says otherwise and the diff decides.
git -C "$repo" checkout -q -B render "$base"
git -C "$repo" clean -qfd
write_lines "$repo" runtime/product.ts 400
git -C "$repo" add -A
git -C "$repo" commit -q -m "branch named render"
PATH="$stub_bin:$PATH" GITHUB_PR_LABELS=render assert_class \
  "a branch name and a label assert nothing" standard \
  --repo "$repo" --event pull_request --base "$base" --head HEAD

# No flag asserts a class, and the --mode flag harness-only takes is not one
# of this script's; --paths-output, which it does take, carries no class.
mode_row_count=0
while IFS= read -r flag; do
  mode_row_count=$((mode_row_count + 1))
  out="$("$CHANGE_SCOPE" "$flag" render --event pull_request --repo "$repo" \
    --base "$base" 2>&1)" && status=0 || status=$?
  assert_eq "no $flag flag reaches this script" \
    "wiring-error: cause=unknown-argument argument=$flag exit 2" \
    "$(first_line "$out") exit $status"
done <<'FLAGS'
--class
--mode
FLAGS
require_rows change-scope-refused-flags "$mode_row_count"

# A measured class needs a range these rules can be read over, which is a
# pull request's merge-base range or a merge group's base-to-head one. The
# fixture is deliberately SMALL: a diff that is standard by its own size on
# every event would answer standard with the event gate deleted too, and the
# rows would prove nothing. This one is micro on both admitted events.
reset_case
set_verifier dirty
write_lines "$repo" runtime/product.ts 10
git -C "$repo" add -A
git -C "$repo" commit -q -m "a diff small enough to be micro"
measured_row_count=0
while IFS= read -r measured_event; do
  measured_row_count=$((measured_row_count + 1))
  PATH="$stub_bin:$PATH" assert_class "the gated fixture is micro on $measured_event" micro \
    --repo "$repo" --event "$measured_event" --base "$base" --head HEAD
done <<'MEASURED'
pull_request
merge_group
MEASURED
require_rows change-scope-measured-events "$measured_row_count"
event_row_count=0
while IFS= read -r gated_event; do
  event_row_count=$((event_row_count + 1))
  PATH="$stub_bin:$PATH" assert_class "$gated_event carries no measured class" standard \
    --repo "$repo" --event "$gated_event" --base "$base" --head HEAD
done <<'EVENTS'
push
workflow_dispatch
schedule
EVENTS
require_rows change-scope-gated-events "$event_row_count"

# An empty pull request has no changed path to read a class from. Every
# ceiling is satisfied by zero lines, so the refusal of an empty path set is
# the only thing between that diff and micro.
reset_case
git -C "$repo" commit -q --allow-empty -m "an empty pull request"
PATH="$stub_bin:$PATH" assert_class "an empty pull request is never measured" standard \
  --repo "$repo" --event pull_request --base "$base" --head HEAD

# Each fault reports its own cause: an endpoint that does not resolve is not
# an empty diff, and an operator reading the job log has to see which it was.
cause_row_count=0
while IFS='|' read -r label expected_cause event_name base_ref; do
  cause_row_count=$((cause_row_count + 1))
  err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
    --event "$event_name" --base "$base_ref" --head HEAD 2>&1 >/dev/null)"
  assert_eq "$label" "$expected_cause" \
    "$(printf '%s\n' "$err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"
done <<'CAUSES'
an unresolved base reports the endpoint|cause=unresolved-endpoint endpoint=deadbeef|pull_request|deadbeef
an unsupported event reports the event|cause=unsupported-event event=release|release|HEAD
CAUSES
require_rows change-scope-causes "$cause_row_count"

# A call with no --base never reaches the measurement: harness-only refuses
# the endpoint first and the empty-path branch repeats that refusal as this
# script's answer. The measurement passes no base-branch resolver of its own,
# so a change to that refusal order would hand it a range nobody named —
# these rows are what keeps the order load-bearing.
baseless_row_count=0
while IFS= read -r baseless_event; do
  baseless_row_count=$((baseless_row_count + 1))
  err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
    --event "$baseless_event" --head HEAD 2>&1 >/dev/null)"
  assert_eq "a call with no base is refused before it is measured ($baseless_event)" \
    "cause=missing-base event=$baseless_event" \
    "$(printf '%s\n' "$err" | sed -n 's/^class: class=standard measured=[a-z]* //p')"
  PATH="$stub_bin:$PATH" assert_class "and it answers standard ($baseless_event)" \
    standard --repo "$repo" --event "$baseless_event" --head HEAD
done <<'BASELESS'
pull_request
push
BASELESS
require_rows change-scope-baseless "$baseless_row_count"

# A refresh that adds a rendered file gains an inventory entry, and the shipped
# harness-only rule refuses a gain: a branch could otherwise name a product
# file as generated. The cause stays in the log beside the render proof's
# verdict, so the operator can see why the proof had to judge gained paths.
reset_case
set_verifier clean
printf '%s\n' '[".kendex-generated.json",".agents/skills/orch/SKILL.md",".agents/skills/orch/added.md"]' \
  >"$repo/.kendex-generated.json"
write_lines "$repo" .agents/skills/orch/added.md 4
git -C "$repo" add -A
git -C "$repo" commit -q -m "a refresh that adds a rendered file"
gain_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "an inventory gain stays in the log beside the render proof" \
  "harness-note: cause=generated-ownership-gain" \
  "$(printf '%s\n' "$gain_err" | grep '^harness-note: ')"

# The committed inventory is what a path's generated ownership is read from,
# so every rule below the harness-only call stands on that read. Where the
# file cannot be read at an endpoint, or holds something that is not a list of
# strings, the cause is the verdict rather than a note: an integrity failure
# of the file the later rules are judged by is not a product diff to measure.
# Each fixture below is a two-line product edit and nothing else, which is the
# diff that answered `micro` while the cause was replayed as a note and the
# size rules carried on, so each row is red on a classifier that carries on.
# The row pins the whole verdict line, since `standard` is also what a large
# diff answers and the class alone would not say which rule refused. The last
# fixture is the one case where this answer arrives ahead of a cause the
# script already had: the inventory is in that diff, so `cause=excluded-path`
# answered it before. Same class, an earlier and truer cause.
#
# A fixture whose committed inventory holds the named state at each endpoint.
# `absent` deletes the file, `keep` leaves what the sandbox wrote, and any
# other value is written as the file's whole content.
integrity_fixture() { # NAME BASE_STATE HEAD_STATE -> prints REPO and BASE SHA
  local name="$1" dir fixture_base
  dir="$(new_repo "$name")"
  inventory_state "$dir" "$2"
  commit_paths "$dir" "the consumer at its base" seed.txt
  fixture_base="$(git -C "$dir" rev-parse HEAD)"
  git -C "$dir" checkout -q -B case "$fixture_base"
  inventory_state "$dir" "$3"
  write_lines "$dir" src/one.ts 2
  git -C "$dir" add -A
  git -C "$dir" commit -q -m "two lines of product code"
  printf '%s %s' "$dir" "$fixture_base"
}
inventory_state() { # REPO STATE
  case "$2" in
    keep) ;;
    absent) rm -f -- "$1/.kendex-generated.json" ;;
    *) printf '%s\n' "$2" >"$1/.kendex-generated.json" ;;
  esac
}

# label | base state | head state | expected cause, BASE standing for the sha
integrity_rows=0
while IFS='|' read -r label base_state head_state cause; do
  integrity_rows=$((integrity_rows + 1))
  read -r integrity_repo integrity_base \
    <<<"$(integrity_fixture "change-scope-$integrity_rows" "$base_state" "$head_state")"
  integrity_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$integrity_repo" \
    --event pull_request --base "$integrity_base" --head HEAD 2>&1 >/dev/null)"
  assert_eq "an inventory $label is never measured" \
    "class: class=standard measured=false ${cause//BASE/$integrity_base}" \
    "$(printf '%s\n' "$integrity_err" | grep '^class: ')"
done <<'INTEGRITY'
that is not a list of strings|not json {|not json {|cause=invalid-generated-paths
the base holds and cannot parse|not json {|keep|cause=invalid-generated-paths
the head endpoint has lost|keep|absent|cause=unreadable-head-inventory head=HEAD
INTEGRITY
require_rows change-scope-integrity "$integrity_rows"

# A base that holds no inventory at all is older than the render that first
# wrote one, a long-lived branch's normal state. Nothing there is generated,
# so the diff is product source and standard is a verdict, measured, whether
# or not the head has gained an inventory since. The row above whose base
# holds an inventory that does not parse is this rule's control: an absent
# file and an unreadable one are two answers.
absent_rows=0
while IFS='|' read -r label head_state; do
  absent_rows=$((absent_rows + 1))
  read -r absent_repo absent_base \
    <<<"$(integrity_fixture "change-scope-absent-$absent_rows" absent "$head_state")"
  absent_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$absent_repo" \
    --event pull_request --base "$absent_base" --head HEAD 2>&1 >/dev/null)"
  assert_eq "a base with no inventory, head $label, is a measured standard" \
    "class: class=standard measured=true cause=base-inventory-absent base=$absent_base" \
    "$(printf '%s\n' "$absent_err" | grep '^class: ')"
done <<'ABSENT'
without one either|absent
that has gained one|[]
ABSENT
require_rows change-scope-absent-base "$absent_rows"

# The control that separates absent from unreadable at git's own read: the
# base commits an inventory, then its blob goes missing, so the tree still
# lists the file and git cannot read it. That is unreadable, never absent.
read -r lost_repo lost_base \
  <<<"$(integrity_fixture change-scope-lost-base-blob '["seed.txt","lost-base-blob"]' '[]')"
lost_blob="$(git -C "$lost_repo" rev-parse "$lost_base:.kendex-generated.json")"
rm -- "${lost_repo:?}/.git/objects/${lost_blob:0:2}/${lost_blob:2}"
lost_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$lost_repo" \
  --event pull_request --base "$lost_base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a base inventory git cannot read is never measured" \
  "class: class=standard measured=false cause=unreadable-base-inventory base=$lost_base" \
  "$(printf '%s\n' "$lost_err" | grep '^class: ')"

# Those three are not a list of the causes that refuse: they are three of the
# causes harness-only raises before it has read the changed paths at all. The
# rule is the other way round. Only the two causes it raises AFTER reading
# every changed path against an inventory it could read leave a diff
# measurable, so every other cause answers standard, the ones below included
# and every cause harness-only adds later. Each fixture is the same two-line
# product edit that answered `micro` while the cause was a note, and each row
# pins the whole verdict line, since `standard` is also what a large diff
# answers and the class alone would not say which rule refused.
#
# A changed path git has to quote is one harness-only cannot look up, so it
# answers `unreadable-changed-path` with the real classifier and no stub.
quoted_repo="$(new_repo change-scope-quoted-path)"
commit_paths "$quoted_repo" "the consumer at its base" seed.txt
quoted_base="$(git -C "$quoted_repo" rev-parse HEAD)"
git -C "$quoted_repo" checkout -q -B case "$quoted_base"
commit_paths "$quoted_repo" "a changed path git has to quote" \
  '.agents/skills/orch/we"ird.md' .agents/skills/orch/SKILL.md
quoted_listed="$(git -C "$quoted_repo" -c core.quotePath=false \
  diff --name-only --no-renames "$quoted_base" HEAD)"
case "$quoted_listed" in
  *'"'*) : ;;
  *) echo "FAIL: git did not quote the fixture path" >&2; exit 1 ;;
esac
printf -v quoted_field '%q' "$(sed -n '$p' <<<"$quoted_listed")"
quoted_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$quoted_repo" \
  --event pull_request --base "$quoted_base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a changed path git had to quote is never measured" \
  "class: class=standard measured=false cause=unreadable-changed-path path=$quoted_field" \
  "$(printf '%s\n' "$quoted_err" | grep '^class: ')"

# A cause the shipped classifier reaches only through a git failure, and a
# cause no classifier emits today, both stand in for the same rule: the script
# owns no list of refusals to keep current. The stub answers false with the
# row's cause over a real two-line product diff, so a script that measured
# instead would answer `micro` on every row here. The package is copied whole
# so the script under test resolves its own reader, list and measurement, and
# a script that fell through would reach a real measurement rather than
# stopping at an unreadable narrow-change list.
stub_pkg="$SANDBOX/stub-pkg"
plant_layout "$stub_pkg" >/dev/null
cat >"$stub_pkg/change-scope/scripts/harness-only" <<'ONLY'
#!/usr/bin/env bash
# The dependency double for the causes a fixture cannot drive: it answers
# false with the cause the row names, over the paths the row names, and names
# the base it was handed as the range's base revision, as harness-only does.
set -euo pipefail
mode=harness
paths_output=""
base=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --mode) mode="$2"; shift 2 ;;
    --paths-output) paths_output="$2"; shift 2 ;;
    --base) base="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$mode" = docs ]; then
  printf 'docs_only=false\n'
  exit 0
fi
[ -z "$paths_output" ] || printf '%s\n' "$STUB_ONLY_PATHS" >"$paths_output"
while IFS= read -r stub_path; do
  [ -n "$stub_path" ] || continue
  printf 'changed-path: path=%s\n' "$stub_path" >&2
done <<<"$STUB_ONLY_PATHS"
printf 'fallback: %s\n' "$STUB_ONLY_CAUSE" >&2
printf 'harness-only: stubbed refusal\n' >&2
[ -z "$base" ] || printf 'base-rev: %s\n' "$base" >&2
printf 'harness_only=false\n'
ONLY
chmod +x "$stub_pkg/change-scope/scripts/harness-only"

stub_repo="$(new_repo change-scope-stub-cause)"
commit_paths "$stub_repo" "the consumer at its base" seed.txt
stub_base="$(git -C "$stub_repo" rev-parse HEAD)"
git -C "$stub_repo" checkout -q -B case "$stub_base"
write_lines "$stub_repo" src/one.ts 2
git -C "$stub_repo" add -A
git -C "$stub_repo" commit -q -m "two lines of product code"

# label | the cause the stub answers with
stub_cause_rows=0
while IFS='|' read -r label cause; do
  stub_cause_rows=$((stub_cause_rows + 1))
  stub_err="$(STUB_ONLY_CAUSE="$cause" STUB_ONLY_PATHS='src/one.ts' \
    PATH="$stub_bin:$PATH" "$stub_pkg/change-scope/scripts/change-scope" \
    --repo "$stub_repo" --event pull_request --base "$stub_base" \
    --head HEAD 2>&1 >/dev/null)"
  assert_eq "$label is never measured" \
    "class: class=standard measured=false $cause" \
    "$(printf '%s\n' "$stub_err" | grep '^class: ')"
done <<'STUBCAUSES'
a path lookup harness-only could not make|cause=file-lookup-failed path=src/one.ts
a cause this script has no rule for|cause=not-a-cause-this-script-knows
STUBCAUSES
require_rows change-scope-stub-cause "$stub_cause_rows"

# A readable ownership finding keeps its note and takes the class the size
# rules earn.
measured_err="$(STUB_ONLY_CAUSE='cause=not-render-owned path=src/one.ts' \
  STUB_ONLY_PATHS='src/one.ts' PATH="$stub_bin:$PATH" \
  "$stub_pkg/change-scope/scripts/change-scope" --repo "$stub_repo" \
  --event pull_request --base "$stub_base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a product path the inventory does not carry is still measured" \
  "class: class=micro measured=true cause=production-within-micro production=2" \
  "$(printf '%s\n' "$measured_err" | grep '^class: ')"

# The two files kendex keeps about itself are owned from the record and
# inventory rows `kendex verify` prints for them, and by name to nobody. They
# were an unconditional grant until KEN-1637: the inventory is what a path's
# generated ownership is read from and the record is what `kendex verify`
# walks, so a diff free to rewrite both was buying the class with its own
# bookkeeping. Now each is a row whose state is kendex's judgement of the
# file, so a document carrying both rows owns the diff and one carrying
# neither owns nothing of it. The fixture commits both names into the base
# inventory first, so harness-only has no gain to refuse and the diff reaches
# this proof; a record that drops an entry its base held is one such diff,
# since the record decides nothing here any more.
book="$(new_repo change-scope-bookkeeping)"
printf '%s\n' '[".kendex-generated.json",".kendex-lock.json",".agents/skills/orch/SKILL.md","CLAUDE.md"]' \
  >"$book/.kendex-generated.json"
printf '%s\n' '{"entries":{"skill:orch:claude":{}}}' >"$book/.kendex-lock.json"
commit_paths "$book" "a consumer carrying both bookkeeping files" seed.txt
book_base="$(git -C "$book" rev-parse HEAD)"
git -C "$book" checkout -q -B case "$book_base"
printf '%s\n' '{"entries":{}}' >"$book/.kendex-lock.json"
printf '%s\n' '[".kendex-generated.json",".kendex-lock.json","CLAUDE.md"]' \
  >"$book/.kendex-generated.json"
git -C "$book" add -A
git -C "$book" commit -q -m "a diff of nothing but kendex's own bookkeeping"
set_verifier clean
PATH="$stub_bin:$PATH" assert_class \
  "a bookkeeping diff is owned from the rows verify prints for both files" \
  render --repo "$book" --event pull_request --base "$book_base" --head HEAD
set_verifier no-bookkeeping
book_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$book" \
  --event pull_request --base "$book_base" --head HEAD 2>&1 >/dev/null)"
assert_eq "and by name from nobody" \
  "class: class=standard measured=true cause=render-path-unowned path=.kendex-generated.json" \
  "$(printf '%s\n' "$book_err" | grep '^class: ')"

# The four spellings that make any naming rule written outside the engine
# wrong, each owned from the position its row printed: a scoped Pi extension
# nested two segments under packages/, a command installed under a suffixed
# name because a skill took its own, a plugin-sourced <plugin>/<item> folded
# on `__` for an Any-rule harness and on `-` for a kebab one, and one leaf
# name installed on two harnesses as two rows carrying different positions.
# The document is the one a real consumer of those items prints, row for
# row; crates/cli/tests/verify_records.rs pins that kendex prints it.
spell="$(new_repo change-scope-spellings)"
printf '%s\n' '[".kendex-generated.json",".kendex-lock.json",".pi/packages/@scope/widgets/index.js",".pi/packages/@scope/widgets/package.json",".agents/skills/second__command/SKILL.md",".claude/skills/data-science__eda/SKILL.md",".opencode/skills/data-science-eda/SKILL.md",".claude/skills/second/SKILL.md",".agents/skills/second/SKILL.md"]' \
  >"$spell/.kendex-generated.json"
commit_paths "$spell" "a consumer on the awkward names" seed.txt
spell_base="$(git -C "$spell" rev-parse HEAD)"
spelling_document() {
  cat <<'DOC'
{"version":1,"clean":true,"checked":6,"failed":0,"rows":[
{"scope":"project","root":"/r","kind":"pi-extension","name":"@scope/widgets","harness":"pi","state":"ok","positions":[{"path":".pi/packages/@scope/widgets","owns":"tree"}]},
{"scope":"project","root":"/r","kind":"command","name":"second","harness":"codex","state":"ok","positions":[{"path":".agents/skills/second__command","owns":"tree"}]},
{"scope":"project","root":"/r","kind":"skill","name":"data-science/eda","harness":"claude","state":"ok","positions":[{"path":".claude/skills/data-science__eda","owns":"tree"}]},
{"scope":"project","root":"/r","kind":"skill","name":"data-science/eda","harness":"opencode","state":"ok","positions":[{"path":".opencode/skills/data-science-eda","owns":"tree"}]},
{"scope":"project","root":"/r","kind":"skill","name":"second","harness":"claude","state":"ok","positions":[{"path":".claude/skills/second","owns":"tree"}]},
{"scope":"project","root":"/r","kind":"skill","name":"second","harness":"codex","state":"ok","positions":[{"path":".agents/skills/second","owns":"tree"}]}
]}
DOC
}
: >"$KENDEX_STUB_CALLS"
echo 0 >"$KENDEX_STUB_STATUS"
spelling_document >"$KENDEX_STUB_LEDGER"
spelling_rows=0
while IFS='|' read -r label expected files; do
  spelling_rows=$((spelling_rows + 1))
  git -C "$spell" checkout -q -B case "$spell_base"
  git -C "$spell" clean -qfd
  for spec in $files; do
    write_lines "$spell" "${spec%:*}" "${spec##*:}"
  done
  git -C "$spell" add -A
  git -C "$spell" commit -q -m "$label"
  PATH="$stub_bin:$PATH" assert_class "$label" "$expected" \
    --repo "$spell" --event pull_request --base "$spell_base" --head HEAD
done <<'SPELLINGS'
a scoped Pi extension is owned from its nested package position|render|.pi/packages/@scope/widgets/index.js:2
a command under a suffixed name is owned from its printed tree|render|.agents/skills/second__command/SKILL.md:2
a plugin-sourced item folded on __ is owned from its printed tree|render|.claude/skills/data-science__eda/SKILL.md:2
a plugin-sourced item folded on - is owned from its printed tree|render|.opencode/skills/data-science-eda/SKILL.md:2
one leaf on two harnesses is owned from two rows|render|.claude/skills/second/SKILL.md:2 .agents/skills/second/SKILL.md:2
SPELLINGS
require_rows change-scope-spellings "$spelling_rows"


# The repository's own allowlist replaces the shipped documentation set.
reset_case
set_verifier dirty
write_lines "$repo" runtime/product.ts 2
git -C "$repo" add -A
git -C "$repo" commit -q -m "configured allowlist"
PATH="$stub_bin:$PATH" HARNESS_CI_TRIVIAL_PATHS='runtime/*' \
  assert_class "a configured allowlist decides trivial" trivial \
  --repo "$repo" --event pull_request --base "$base" --head HEAD
assert_eq "a configured allowlist proves no quick change" "quick-proof: proved=false" \
  "$(PATH="$stub_bin:$PATH" HARNESS_CI_TRIVIAL_PATHS='runtime/*' "$CHANGE_SCOPE" \
    --repo "$repo" --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null |
    sed -n '/^quick-proof: /p')"

# The allowlist holds at any size, and it replaces the documentation set.
# label | expected | file:lines
allowlist_rows=0
while IFS='|' read -r label expected spec; do
  allowlist_rows=$((allowlist_rows + 1))
  reset_case
  set_verifier dirty
  write_lines "$repo" "${spec%:*}" "${spec##*:}"
  git -C "$repo" add -A
  git -C "$repo" commit -q -m "$label"
  PATH="$stub_bin:$PATH" HARNESS_CI_TRIVIAL_PATHS='runtime/*' \
    assert_class "$label" "$expected" \
    --repo "$repo" --event pull_request --base "$base" --head HEAD
done <<'CASES'
allowlisted-past-small|trivial|runtime/product.ts:200
docs-outside-a-configured-allowlist|standard|docs/plans/v2.md:400
CASES
require_rows change-scope-allowlist-table "$allowlist_rows"

# The quick proof a review request may be skipped on: Markdown at any path,
# a kendex settings file and a JSON settings file on a pull request prove
# it; a template under docs/, which the docs set also takes, a nested
# project's harness registry or Gemini settings, Markdown a repository allowlist admits and a
# merge group do not. Each row run against
# SCRIPT, or the rows LABELS names one per line, as one
# `LABEL<TAB>WANT<TAB>GOT` line.
quick_rows() { # SCRIPT [LABELS]
  local script="$1" only="${2:-}" label class proved spec event allowlist err
  while IFS='|' read -r label class proved spec event allowlist; do
    if [ -n "$only" ] && ! grep -qxF -- "$label" <<<"$only"; then continue; fi
    reset_case
    set_verifier dirty
    write_lines "$repo" "${spec%:*}" "${spec##*:}"
    git -C "$repo" add -A || return
    git -C "$repo" commit -q -m "$label" || return
    [ "$allowlist" != - ] || allowlist=""
    err="$(env -u HARNESS_CI_TRIVIAL_PATHS ${allowlist:+"HARNESS_CI_TRIVIAL_PATHS=$allowlist"} \
      PATH="$stub_bin:$PATH" "$script" \
      --repo "$repo" --event "$event" --base "$base" --head HEAD 2>&1 >/dev/null)" || return
    printf '%s\t%s\t%s\n' "$label" "class=$class quick-proof: proved=$proved" \
      "$(sed -n 's/^class: \(class=[^ ]*\).*/\1/p' <<<"$err") $(sed -n '/^quick-proof: /p' <<<"$err")"
  done <<'QUICK'
docs-set markdown proves a quick change|trivial|true|docs/guide.md:2|pull_request|-
a template under docs proves none|trivial|false|docs/authoring/templates/hook.sh:2|pull_request|-
Markdown outside docs proves a quick change|trivial|true|notes/plan.md:2|pull_request|-
a settings file proves a quick change|trivial|true|kendex.settings.toml:2|pull_request|-
a JSON settings file proves a quick change|trivial|true|.vscode/settings.json:2|pull_request|-
a nested project's harness registry proves none|standard|false|sub/.claude/settings.json:2|pull_request|-
a nested project's Gemini settings proves none|standard|false|sub/.gemini/settings.json:2|pull_request|-
Markdown a repository allowlist admits proves none|trivial|false|notes/plan.md:2|pull_request|notes/*
a merge group proves none|trivial|false|docs/guide.md:2|merge_group|-
QUICK
}
quick_out="$(quick_rows "$CHANGE_SCOPE")"
quick_row_count=0
while IFS=$'\t' read -r label want got; do
  quick_row_count=$((quick_row_count + 1))
  assert_eq "$label" "$want" "$got"
done <<<"$quick_out"
require_rows change-scope-quick "$quick_row_count"

# The proof weighs a private checkout of --head, never the judged checkout.
# A judged checkout carrying an arming record is one kendex verify would run a
# package's declared checker in, out of the tree under judgement, so the
# private checkout's git directory holds no record and the class is still
# earned there. Each row reads the tree the verifier ran in off the stub: the
# commit checked out and how many records its git directories hold.
reset_case
set_verifier clean
write_lines "$repo" .agents/skills/orch/app.ts 4
git -C "$repo" add -A
git -C "$repo" commit -q -m "render in an armed checkout"
armed_head="$(git -C "$repo" rev-parse HEAD)"
mkdir -p "$repo/.git/kendex/armed/commit-guards"
: >"$repo/.git/kendex/armed/commit-guards/-record"
armed_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$repo" \
  --event pull_request --base "$base" --head HEAD 2>&1 >/dev/null)"
assert_eq "an armed checkout's render-only range is a render" \
  "class: class=render measured=true cause=renders-match-their-sources" \
  "$(printf '%s\n' "$armed_err" | grep '^class: ')"
assert_eq "and the verifier ran once, at the head, where no record is" \
  "head=$armed_head records=0" "$(cat "$KENDEX_STUB_TREES")"
# Must-fail control: the same armed fixture with the render hand-edited away
# from its source, which the verifier fails, is not a render.
set_verifier dirty
PATH="$stub_bin:$PATH" assert_class "a hand edit in an armed checkout is not a render" \
  standard --repo "$repo" --event pull_request --base "$base" --head HEAD
rm -rf -- "${repo:?}/.git/kendex"

# The record can sit where only ONE of the two git directories reaches it. In
# a linked worktree --git-dir answers .git/worktrees/<name>, which holds no
# record, while --git-common-dir answers the main checkout's .git, which does.
# That is the shape this repository is checked out in, and the reason the
# proof's checkout is not a `git worktree add`: one would read the record
# through the common directory.
armed_main="$(new_repo change-scope-armed-main)"
commit_paths "$armed_main" baseline seed.txt
armed_base="$(git -C "$armed_main" rev-parse HEAD)"
armed_case="$SANDBOX/change-scope-armed-worktree"
git -C "$armed_main" worktree add -q -b armed-case "$armed_case" "$armed_base"
write_lines "$armed_case" .agents/skills/orch/SKILL.md 4
git -C "$armed_case" add -A
git -C "$armed_case" commit -q -m "a render inside a linked worktree"
armed_case_head="$(git -C "$armed_case" rev-parse HEAD)"
mkdir -p "$armed_main/.git/kendex/armed/commit-guards"
: >"$armed_main/.git/kendex/armed/commit-guards/-record"
armed_case_gitdir="$(cd -- "$armed_case" && git rev-parse --git-dir)"
case "$armed_case_gitdir" in /*) ;; *) armed_case_gitdir="$armed_case/$armed_case_gitdir" ;; esac
assert_eq "the worktree's own git directory holds no record" "absent" \
  "$([ -d "$armed_case_gitdir/kendex/armed" ] && echo present || echo absent)"
set_verifier clean
PATH="$stub_bin:$PATH" \
  assert_class "a worktree of an armed main checkout is a render" \
  render --repo "$armed_case" --event pull_request --base "$armed_base" --head HEAD
assert_eq "and the verifier ran at the head, where no record is" \
  "head=$armed_case_head records=0" "$(cat "$KENDEX_STUB_TREES")"

# The judged checkout's own commit is not what the proof weighs either: a
# checkout sitting at the base while --head names the branch has verify weigh
# --head, and a render there is still a render.
reset_case
set_verifier clean
write_lines "$repo" .agents/skills/orch/SKILL.md 4
git -C "$repo" add -A
git -C "$repo" commit -q -m "a render the checkout does not sit at"
elsewhere_head="$(git -C "$repo" rev-parse HEAD)"
git -C "$repo" checkout -q --detach "$base"
PATH="$stub_bin:$PATH" assert_class "a checkout at the base still classifies --head" \
  render --repo "$repo" --event pull_request --base "$base" --head "$elsewhere_head"
assert_eq "and the verifier weighed --head, not the checkout's own commit" \
  "head=$elsewhere_head records=0" "$(cat "$KENDEX_STUB_TREES")"

# A private checkout that cannot be made is refused, and the verifier never
# runs in a partial tree. harness-only reads the trees and the inventory blob,
# never the changed file's own blob, so deleting that loose object leaves the
# range readable and the checkout impossible.
unmade="$(new_repo change-scope-unmade-checkout)"
commit_paths "$unmade" baseline seed.txt
unmade_base="$(git -C "$unmade" rev-parse HEAD)"
commit_paths "$unmade" "a render whose blob goes missing" .agents/skills/orch/app.ts
unmade_head="$(git -C "$unmade" rev-parse HEAD)"
unmade_blob="$(git -C "$unmade" rev-parse "HEAD:.agents/skills/orch/app.ts")"
rm -- "${unmade:?}/.git/objects/${unmade_blob:0:2}/${unmade_blob:2}"
set_verifier clean
unmade_err="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" --repo "$unmade" \
  --event pull_request --base "$unmade_base" --head HEAD 2>&1 >/dev/null)"
assert_eq "a head that cannot be checked out is refused, naming it" \
  "class: class=standard measured=false cause=head-checkout-failed head=$unmade_head" \
  "$(printf '%s\n' "$unmade_err" | grep '^class: ')"
assert_eq "and the verifier was not run" "0" \
  "$(wc -l <"$KENDEX_STUB_CALLS" | tr -d ' ')"

# An installed package layout, so a classifier standing there resolves the
# same siblings the shipped one does. A case that needs a mutant writes its
# own body over the path this prints.
plant_package() { # ROOT -> prints the planted change-scope path
  plant_layout "$1" review-settings >/dev/null
  printf '%s' "$1/change-scope/scripts/change-scope"
}


# The measurement reads the base this call named, not the checkout's default
# branch. A stacked branch is measured against its parent, and a checkout
# whose default branch is not main is measured at all.
stacked="$(new_repo change-scope-stacked)"
commit_paths "$stacked" baseline seed.txt
stacked_base="$(git -C "$stacked" rev-parse HEAD)"
git -C "$stacked" checkout -q -B parent "$stacked_base"
write_lines "$stacked" runtime/parent.conf 400
git -C "$stacked" add -A
git -C "$stacked" commit -q -m parent
parent="$(git -C "$stacked" rev-parse HEAD)"
git -C "$stacked" checkout -q -B child "$parent"
write_lines "$stacked" runtime/child.conf 5
git -C "$stacked" add -A
git -C "$stacked" commit -q -m child
set_verifier dirty
PATH="$stub_bin:$PATH" assert_class "a stacked branch is measured against its parent" micro \
  --repo "$stacked" --event pull_request --base "$parent" --head HEAD
PATH="$stub_bin:$PATH" assert_class "and against the default branch it is not" standard \
  --repo "$stacked" --event pull_request --base "$stacked_base" --head HEAD

trunk="$SANDBOX/change-scope-trunk"
mkdir -p "$trunk"
git -C "$trunk" init -q -b trunk
git -C "$trunk" config user.email harness-ci@example.invalid
git -C "$trunk" config user.name "harness-ci tests"
write_inventory "$trunk"
commit_paths "$trunk" baseline seed.txt
trunk_base="$(git -C "$trunk" rev-parse HEAD)"
git -C "$trunk" checkout -q -B case "$trunk_base"
write_lines "$trunk" runtime/product.ts 5
git -C "$trunk" add -A
git -C "$trunk" commit -q -m change
PATH="$stub_bin:$PATH" assert_class "a checkout whose default branch is not main is measured" micro \
  --repo "$trunk" --event pull_request --base "$trunk_base" --head HEAD


# The v1 consumer refresh classifier reads these settings from the committed
# base. Vsys supplies this allowlist to its consumer refresh workflow.
vsys_allow='SECOND_OPINION_* ORCH_LANE_* ORCH_REPORT_* AGENT_RUNTIME_TMUX_* AGENT_RUNTIME_ACCOUNT_* AGENT_RUNTIME_CODEX_* ORCH_OWNER_* LINEAR_* REVIEWER_SLOT_BUDGET'
legacy_repo="$(new_repo change-scope-legacy-settings)"
# The docs refusal fixture stages its executable bit independently of the
# host filesystem's executable mode support.
git -C "$legacy_repo" config core.filemode false
mkdir -p "$legacy_repo/.kendex" "$legacy_repo/.agents/skills/slack"
printf '%s\n' '[env]' 'SECOND_OPINION_MODEL = "old"' 'SLACK_POLL_SECONDS = "15"' \
  'ORCH_SIZE_TEST_PATHS = "none/*"' >"$legacy_repo/kendex.settings.toml"
printf '%s\n' '[env]' 'SECOND_OPINION_EFFORT = "low"' >"$legacy_repo/.kendex/settings.toml"
printf '%s\n' '# Slack' >"$legacy_repo/.agents/skills/slack/SKILL.md"
printf '%s\n' '[env]' '# ci: unread' 'SLACK_POLL_SECONDS = "15"' \
  >"$legacy_repo/.agents/skills/slack/kendex.settings.toml.example"
printf '%s\n' '[".agents/skills/slack/SKILL.md",".agents/skills/slack/kendex.settings.toml.example"]' \
  >"$legacy_repo/.kendex-generated.json"
commit_paths "$legacy_repo" 'settings before any override' seed.txt
legacy_bare="$(git -C "$legacy_repo" rev-parse HEAD)"

# label | base override | change | class | allowlist warnings | ceiling warnings
# | optional structured measured/cause prefix | launch class
legacy_rows=0
while IFS='|' read -r label override change expected allow_warnings max_warnings proof launch_class; do
  legacy_rows=$((legacy_rows + 1))
  git -C "$legacy_repo" checkout -q -B legacy-case "$legacy_bare"
  legacy_settings="$legacy_repo/kendex.settings.toml"
  case "$override" in
    allow | both | revoked | malformed-inventory | family | docs-unreadable | protection)
      printf 'HARNESS_CI_TRIVIAL_SETTINGS = "%s"\n' "$vsys_allow" >>"$legacy_settings" ;;
    classifier)
      printf 'HARNESS_CI_TRIVIAL_SETTINGS = "%s ORCH_SIZE_TEST_PATHS"\n' "$vsys_allow" >>"$legacy_settings" ;;
    remove)
      printf 'HARNESS_CI_TRIVIAL_SETTINGS = "%s %s"\n' "$vsys_allow" \
        '!@(SLACK_POLL_SECONDS|SECOND_OPINION_MODEL)' >>"$legacy_settings" ;;
  esac
  case "$override" in
    both | max)
      printf 'HARNESS_CI_TRIVIAL_MAX_LINES = "30"\n' >>"$legacy_settings" ;;
    lower)
      printf 'HARNESS_CI_TRIVIAL_MAX_LINES = "1"\n' >>"$legacy_settings" ;;
    invalid)
      printf 'HARNESS_CI_TRIVIAL_MAX_LINES = "30 "\n' >>"$legacy_settings" ;;
  esac
  case "$change" in
    multiline)
      printf '\n[tool]\nBODY = """\n# before\n"""\n' >>"$legacy_repo/.kendex/settings.toml" ;;
    docs-unreadable)
      printf 'HARNESS_CI_DOCS_PATHS = "README.md"\n' >>"$legacy_settings"
      write_lines "$legacy_repo" README.md 1 ;;
    paired-lock)
      printf '%s\n' '[package]' 'name = "app"' 'version = "0.1.0"' '[workspace]' >"$legacy_repo/Cargo.toml"
      printf '%s\n' 'version = 4' '[[package]]' 'name = "app"' 'version = "0.1.0"' >"$legacy_repo/Cargo.lock"
      if ! python3 -I -c 'import tomllib' >/dev/null 2>&1; then
        proof="measured=true cause=settings-not-trivial reason=paths"
      fi ;;
    protection)
      printf 'HARNESS_CI_TRIVIAL_PATHS = "runtime/*"\n' >>"$legacy_settings"
      mkdir -p "$legacy_repo/runtime/src"
      printf '%s\n' '#[test]' 'fn old_test() {}' 'fn kept() {}' >"$legacy_repo/runtime/src/lib.rs" ;;
  esac
  if [ "$override" = family ]; then
    printf '%s\n' '[env]' '# keys: SLACK_POLL_<NAME>' '# ci: unread' 'SLACK_POLL_SECONDS = "15"' \
      >"$legacy_repo/.agents/skills/slack/kendex.settings.toml.example"
  fi
  if [ "$override" != absent ]; then
    git -C "$legacy_repo" add -A
    git -C "$legacy_repo" commit -q -m 'trusted settings override'
  fi
  legacy_fork="$(git -C "$legacy_repo" rev-parse HEAD)"
  case "$override" in
    revoked)
      printf '%s\n' '[env]' 'SLACK_POLL_SECONDS = "15"' \
        >"$legacy_repo/.agents/skills/slack/kendex.settings.toml.example"
      git -C "$legacy_repo" commit -q -am 'target revokes the declaration' ;;
    malformed-inventory)
      printf '%s\n' '[{"path":".agents/skills/slack/SKILL.md"}]' \
        >"$legacy_repo/.kendex-generated.json"
      git -C "$legacy_repo" commit -q -am 'target inventory has an incomplete adoption row' ;;
  esac
  legacy_base="$(git -C "$legacy_repo" rev-parse HEAD)"
  git -C "$legacy_repo" checkout -q --detach "$legacy_fork"
  case "$change" in
    model)
      printf 'SECOND_OPINION_MODEL = "new"\n' >>"$legacy_repo/.kendex/settings.toml" ;;
    delete-model)
      printf '%s\n' '[env]' >"$legacy_repo/.kendex/settings.toml" ;;
    both-files)
      printf 'SECOND_OPINION_NEW = "one"\n' >>"$legacy_settings"
      printf 'REVIEWER_SLOT_BUDGET = "2"\n' >>"$legacy_repo/.kendex/settings.toml" ;;
    large-settings)
      for n in {1..31}; do
        printf 'SECOND_OPINION_ROUTE_%s = "local"\n' "$n" >>"$legacy_settings"
      done ;;
    declared)
      printf 'SLACK_POLL_SECONDS = "30"\n' >>"$legacy_repo/.kendex/settings.toml" ;;
    classifier-key)
      printf 'ORCH_SIZE_TEST_PATHS = "checks/*"\n' >>"$legacy_repo/.kendex/settings.toml" ;;
    head-allow)
      printf 'HARNESS_CI_TRIVIAL_SETTINGS = "OTHER_*"\nOTHER_KEY = "value"\n' \
        >>"$legacy_repo/.kendex/settings.toml" ;;
    head-max)
      printf 'HARNESS_CI_TRIVIAL_MAX_LINES = "90"\n' >>"$legacy_repo/.kendex/settings.toml"
      write_lines "$legacy_repo" README.md 31 ;;
    small-doc | large-doc)
      lines=30
      [ "$change" != large-doc ] || lines=31
      write_lines "$legacy_repo" README.md "$lines" ;;
    mixed)
      printf 'SECOND_OPINION_MODE = "local"\n' >>"$legacy_settings"
      write_lines "$legacy_repo" README.md 30 ;;
    revoked)
      printf 'SECOND_OPINION_MODEL = "new"\n' >>"$legacy_repo/.kendex/settings.toml"
      sed 's/SLACK_POLL_SECONDS = "15"/SLACK_POLL_SECONDS = "30"/' "$legacy_settings" \
        >"$SANDBOX/legacy-edit"
      mv -- "$SANDBOX/legacy-edit" "$legacy_settings" ;;
    multiline)
      sed 's/^# before$/# after/' "$legacy_repo/.kendex/settings.toml" >"$SANDBOX/legacy-edit"
      mv -- "$SANDBOX/legacy-edit" "$legacy_repo/.kendex/settings.toml" ;;
    unparsed)
      printf "%s\n" "SECOND_OPINION_MODEL = 'a'b'" >>"$legacy_repo/.kendex/settings.toml" ;;
    repair)
      sed 's/"30 "/"30"/' "$legacy_settings" >"$SANDBOX/legacy-edit"
      mv -- "$SANDBOX/legacy-edit" "$legacy_settings" ;;
    docs-unreadable)
      printf 'SECOND_OPINION_MODEL = "new"\n' >>"$legacy_repo/.kendex/settings.toml"
      git -C "$legacy_repo" update-index --chmod=+x README.md ;;
    product)
      printf 'SECOND_OPINION_MODEL = "new"\n' >>"$legacy_repo/.kendex/settings.toml"
      write_lines "$legacy_repo" runtime/product.ts 1 ;;
    paired-lock)
      printf 'SECOND_OPINION_MODEL = "new"\n' >>"$legacy_repo/.kendex/settings.toml"
      for file in Cargo.toml Cargo.lock; do
        sed 's/version = "0.1.0"/version = "0.2.0"/' "$legacy_repo/$file" >"$SANDBOX/legacy-edit"
        mv -- "$SANDBOX/legacy-edit" "$legacy_repo/$file"
      done ;;
    protection)
      printf 'SECOND_OPINION_MODEL = "new"\n' >>"$legacy_repo/.kendex/settings.toml"
      printf '%s\n' 'fn kept() {}' >"$legacy_repo/runtime/src/lib.rs" ;;
    registry)
      write_lines "$legacy_repo" .claude/settings.json 2 ;;
    sources)
      printf '[sources.candidate]\nurl = "https://example.invalid/cat.git"\n' \
        >"$legacy_repo/kendex.toml" ;;
    lock)
      write_lines "$legacy_repo" .kendex-lock.json 2 ;;
    out-of-table)
      printf '[tool]\nSECOND_OPINION_NEW = "v"\n' >>"$legacy_settings" ;;
  esac
  git -C "$legacy_repo" add -A
  git -C "$legacy_repo" commit -q -m "$label"
  legacy_status=0
  legacy_out="$(PATH="$stub_bin:$PATH" \
    HARNESS_CI_TRIVIAL_SETTINGS='OTHER_*' HARNESS_CI_TRIVIAL_MAX_LINES=200 \
    "$CHANGE_SCOPE" --repo "$legacy_repo" --event pull_request \
      --base "$legacy_base" --head HEAD 2>"$SANDBOX/legacy-stderr")" || legacy_status=$?
  assert_eq "$label class" "change_class=$expected exit=0" "$legacy_out exit=$legacy_status"
  assert_eq "$label allowlist warning count" "$allow_warnings" \
    "$(grep -c '^change-scope-warning=deprecated-setting setting=HARNESS_CI_TRIVIAL_SETTINGS ' \
      "$SANDBOX/legacy-stderr" || true)"
  assert_eq "$label ceiling warning count" "$max_warnings" \
    "$(grep -c '^change-scope-warning=deprecated-setting setting=HARNESS_CI_TRIVIAL_MAX_LINES ' \
      "$SANDBOX/legacy-stderr" || true)"
  if [ -n "$proof" ]; then
    class_line="$(sed -n '/^class: /p' "$SANDBOX/legacy-stderr")"
    expected_class_line="class: class=$expected $proof"
    assert_eq "$label measurement and cause" "$expected_class_line" \
      "${class_line:0:${#expected_class_line}}"
  fi
  if [ -n "$launch_class" ]; then
    launch_status=0
    launch_out="$(PATH="$stub_bin:$PATH" "$CHANGE_SCOPE" launch --repo "$legacy_repo" \
      --base "$legacy_base" --head HEAD 2>"$SANDBOX/legacy-launch-stderr")" || launch_status=$?
    assert_eq "$label launch class" "change_class=$launch_class exit=0" "$launch_out exit=$launch_status"
    assert_eq "$label launch migration warning" \
      "$(sed -n '/^change-scope-warning=deprecated-setting /p' "$SANDBOX/legacy-stderr")" \
      "$(sed -n '/^change-scope-warning=deprecated-setting /p' "$SANDBOX/legacy-launch-stderr")"
    assert_eq "$label launch class footer" "class: class=$launch_class measured=true" \
      "$(tail -1 "$SANDBOX/legacy-launch-stderr" | cut -d ' ' -f 1-3)"
  fi
done <<'LEGACY_SETTINGS'
a Vsys key addition uses the trusted allowlist|allow|model|trivial|1|0||micro
a Vsys key deletion uses the trusted allowlist|allow|delete-model|trivial|1|0
multiple settings files warn once|allow|both-files|trivial|1|0
an explicit ceiling exempts admitted settings alone|both|large-settings|trivial|1|0
both overrides apply to a mixed range|both|mixed|standard|1|1|measured=true cause=settings-not-trivial reason=ceiling
a declared key remains admitted with a positive allowlist|allow|declared|trivial|1|0
a negative glob removes a declared key|remove|declared|standard|1|0
a negative glob overrides a positive match|remove|model|standard|1|0
a second settings file changes a key the base has revoked|revoked|revoked|standard|1|0|measured=true cause=unadmitted-change path=kendex.settings.toml
a declaration cannot admit a named key family|family|declared|standard|1|0|measured=true cause=unadmitted-change
a malformed named base inventory cannot attest an allowlist|malformed-inventory|model|standard|1|0|measured=false cause=declarations-unreadable step=inventory
a multiline value change outside the env table remains excluded|allow|multiline|standard|1|0|measured=true cause=multiline-string
a head settings file the reader cannot parse remains unmeasured|allow|unparsed|standard|1|0|measured=false cause=settings-unparsed
a mixed range whose docs proof failed remains unmeasured|docs-unreadable|docs-unreadable|standard|1|0|measured=false cause=documentation-paths-unreadable
a product path makes admitted settings nontrivial|allow|product|standard|1|0|measured=true cause=settings-not-trivial reason=paths
a paired dependency lock makes admitted settings nontrivial|allow|paired-lock|standard|1|0|measured=true cause=settings-not-trivial reason=paired-lock
a test protection removal keeps its cause|protection|protection|standard|1|0|measured=true cause=protection-removed
a base classification key stays outside the allowlist|classifier|classifier-key|standard|1|0
an allowlisted name outside the env table stays excluded|allow|out-of-table|standard|1|0
a head cannot widen the allowlist or use the environment|allow|head-allow|standard|1|0
a head-only allowlist leaves the current default|absent|head-allow|trivial|0|0
a head cannot raise the committed ceiling|lower|head-max|small|0|1
an explicit ceiling includes its boundary|max|small-doc|trivial|0|1||micro
an explicit ceiling excludes one more line|max|large-doc|small|0|1
an invalid ceiling can be repaired through the standard route|invalid|repair|standard|0|1|measured=true cause=invalid-setting setting=HARNESS_CI_TRIVIAL_MAX_LINES
the default has no ceiling|absent|large-doc|trivial|0|0
the default keeps settings trivial without admission|absent|out-of-table|trivial|0|0
a harness registry remains standard|both|registry|standard|0|0
a catalog selection change remains standard|both|sources|standard|0|0
a lock change remains standard|both|lock|standard|0|0
LEGACY_SETTINGS
require_rows change-scope-legacy-settings "$legacy_rows"

# The judged tree's configuration decides nothing. A render root its working
# tree names does not move the measurement, and the private env file the
# settings name never runs, whether the base revision or the working tree
# names it. The working tree is the only place a branch can put a setting the
# diff does not carry, and a classifier reading the judged checkout's own
# settings file answers micro here.
hostile="$(new_repo change-scope-hostile)"
cat >"$hostile/kendex.settings.toml" <<'SETTINGS'
[env]
KENDEX_ENV_FILE = "ci/env.sh"
SETTINGS
mkdir -p "$hostile/ci"
marker="$SANDBOX/hostile-marker"
printf 'touch %s\n' "$marker" >"$hostile/ci/env.sh"
commit_paths "$hostile" baseline seed.txt
hostile_base="$(git -C "$hostile" rev-parse HEAD)"
git -C "$hostile" checkout -q -B case "$hostile_base"
write_lines "$hostile" runtime/agent.conf 300
write_lines "$hostile" agent.conf 1
git -C "$hostile" add -A
git -C "$hostile" commit -q -m "a tree that would rather be small"
cat >"$hostile/kendex.settings.toml" <<'SETTINGS'
[env]
ORCH_SIZE_RENDER_ROOTS = "runtime"
KENDEX_ENV_FILE = "ci/env.sh"
SETTINGS
set_verifier dirty
PATH="$stub_bin:$PATH" assert_class \
  "the judged tree cannot choose the roots it is scored against" standard \
  --repo "$hostile" --event pull_request --base "$hostile_base" --head HEAD
assert_eq "and the file its settings name never ran" "absent" \
  "$([ -e "$marker" ] && echo present || echo absent)"

# The base tip's test glob moves a script from production to test. The
# process environment outranks that file.
ladder="$(new_repo change-scope-ladder)"
printf '[env]\nORCH_SIZE_TEST_PATHS = "checks/*"\n' >"$ladder/kendex.settings.toml"
commit_paths "$ladder" baseline seed.txt
ladder_base="$(git -C "$ladder" rev-parse HEAD)"
git -C "$ladder" checkout -q -B case "$ladder_base"
write_lines "$ladder" checks/probe.sh 30
git -C "$ladder" add -A
git -C "$ladder" commit -q -m "a check script the base settings call a test"
while IFS='|' read -r label test_paths expected; do
  [ -n "$label" ] || continue
  ladder_err="$(env -u ORCH_SIZE_TEST_PATHS -u ORCH_SIZE_RENDER_ROOTS ${test_paths:+ORCH_SIZE_TEST_PATHS="$test_paths"} \
    "$CHANGE_SCOPE" --repo "$ladder" --event pull_request --base "$ladder_base" \
    --head HEAD 2>&1 >/dev/null)" || true
  assert_eq "$label" "$expected" "$(printf '%s\n' "$ladder_err" | grep '^class: ')"
done <<'LADDER'
change-scope reads the test glob from the base revision's settings||class: class=micro measured=true cause=production-within-micro production=0
and the process environment outranks that file|none/*|class: class=small measured=true cause=production-within-small subsystem=checks
LADDER
# .kendex/settings.toml outranks kendex.settings.toml.
order="$(new_repo change-scope-ladder-order)"
printf '[env]\nORCH_SIZE_TEST_PATHS = "none/*"\n' >"$order/kendex.settings.toml"
mkdir -p "$order/.kendex"
printf '[env]\nORCH_SIZE_TEST_PATHS = "checks/*"\n' >"$order/.kendex/settings.toml"
commit_paths "$order" baseline seed.txt
order_base="$(git -C "$order" rev-parse HEAD)"
git -C "$order" checkout -q -B case "$order_base"
write_lines "$order" checks/probe.sh 30
git -C "$order" add -A
git -C "$order" commit -q -m "a check script the two base files disagree about"
order_err="$(env -u ORCH_SIZE_TEST_PATHS -u ORCH_SIZE_RENDER_ROOTS \
  "$CHANGE_SCOPE" --repo "$order" --event pull_request --base "$order_base" \
  --head HEAD 2>&1 >/dev/null)" || true
assert_eq ".kendex/settings.toml outranks kendex.settings.toml" \
  "class: class=micro measured=true cause=production-within-micro production=0" \
  "$(printf '%s\n' "$order_err" | grep '^class: ')"
# The settings are the base endpoint's, never the merge base's: the author
# picks the merge base by choosing where to fork. Main allowlists src/ after
# the fork point, which takes away the documentation set, so a 10-line doc
# forked before that commit is classed as one forked at the tip is.
forked="$(new_repo change-scope-fork-point)"
commit_paths "$forked" baseline seed.txt
fork_old="$(git -C "$forked" rev-parse HEAD)"
printf '[env]\nHARNESS_CI_TRIVIAL_PATHS = "src/*"\n' >"$forked/kendex.settings.toml"
commit_paths "$forked" "main tightens the trivial allowlist" seed.txt
fork_tip="$(git -C "$forked" rev-parse HEAD)"
fork_rows=0
while IFS='|' read -r label fork_at; do
  fork_rows=$((fork_rows + 1))
  git -C "$forked" checkout -q -B "case-$fork_rows" "$fork_at"
  write_lines "$forked" docs/guide.md 10
  git -C "$forked" add -A
  git -C "$forked" commit -q -m "a short doc"
  fork_err="$(env -u HARNESS_CI_TRIVIAL_PATHS \
    -u ORCH_SIZE_TEST_PATHS -u ORCH_SIZE_RENDER_ROOTS \
    "$CHANGE_SCOPE" --repo "$forked" --event pull_request --base "$fork_tip" \
    --head HEAD 2>&1 >/dev/null)" || true
  assert_eq "$label" \
    "class: class=micro measured=true cause=production-within-micro production=10" \
    "$(printf '%s\n' "$fork_err" | grep '^class: ')"
done <<FORKS
a doc forked at the tip is classed under the tip's allowlist|$fork_tip
a doc forked before main tightened it is classed the same way|$fork_old
FORKS
require_rows change-scope-fork-point "$fork_rows"

# A base settings file kendex-env.sh refuses measures nothing: a
# literal with an embedded apostrophe is outside the settings contract.
refused="$(new_repo change-scope-base-refused)"
printf "[env]\nORCH_SIZE_TEST_PATHS = 'checks/'*'\n" >"$refused/kendex.settings.toml"
commit_paths "$refused" baseline seed.txt
refused_base="$(git -C "$refused" rev-parse HEAD)"
git -C "$refused" checkout -q -B case "$refused_base"
write_lines "$refused" checks/probe.sh 3
git -C "$refused" add -A
git -C "$refused" commit -q -m "a small diff over a refused settings file"
refused_err="$(env -u ORCH_SIZE_TEST_PATHS -u ORCH_SIZE_RENDER_ROOTS \
  "$CHANGE_SCOPE" --repo "$refused" --event pull_request --base "$refused_base" \
  --head HEAD 2>&1 >/dev/null)" || true
assert_eq "a base settings file the reader refuses answers standard, unmeasured" \
  "class: class=standard measured=false cause=base-settings-unreadable base=$refused_base" \
  "$(printf '%s\n' "$refused_err" | grep '^class: ')"

# A lane and CI classify one diff alike. CI's classify step may carry
# ORCH_SIZE_TEST_PATHS in its environment; a lane's run of the classifier
# carries none, which the lane rows run, and the classifier takes the glob
# from the base endpoint's settings instead. A script beside a fixture only that glob calls a test answers one class both
# ways: the fixture's lines are test lines, and the fixture, moved a level
# down or up, sits in no subsystem. So does a render-root copy only the
# glob's reading of the path past the render root calls a test, a mirror of
# a source beside it or one with none, and its lines are test lines too.
# Each end of a rename is judged on its own: a production file moved into a
# test directory still leaves its old subsystem behind, and a test file moved
# out of one leaves none.
fixture="$(new_repo change-scope-fixture)"
fixture_globs='bin/fixtures/* skills/*/fixtures/*'
printf '[env]\nORCH_SIZE_TEST_PATHS = "%s"\n' "$fixture_globs" >"$fixture/kendex.settings.toml"
write_lines "$fixture" bin/fixtures/kept.txt 40
write_lines "$fixture" bin/fixtures/deep/nested.txt 43
write_lines "$fixture" lib/core.sh 41
write_lines "$fixture" payload/tests/data.conf 42
commit_paths "$fixture" baseline seed.txt
fixture_base="$(git -C "$fixture" rev-parse HEAD)"
fixture_rows=0
while IFS='|' read -r label script_lines fixture_edit expected; do
  fixture_rows=$((fixture_rows + 1))
  git -C "$fixture" checkout -q -B "case-$fixture_rows" "$fixture_base"
  write_lines "$fixture" runtime/probe.sh "$script_lines"
  case "$fixture_edit" in
    add) write_lines "$fixture" bin/fixtures/probe.txt 40 ;;
    mirror)
      write_lines "$fixture" bin/fixtures/probe.txt 40
      write_lines "$fixture" .agents/bin/fixtures/probe.txt 40 ;;
    unpaired-mirror) write_lines "$fixture" .claude/skills/x/fixtures/data 40 ;;
    move)
      mkdir -p "$fixture/bin/fixtures/moved"
      git -C "$fixture" mv bin/fixtures/kept.txt bin/fixtures/moved/kept.txt ;;
    move-up) git -C "$fixture" mv bin/fixtures/deep/nested.txt bin/fixtures/nested.txt ;;
    into-test)
      mkdir -p "$fixture/runtime/tests"
      git -C "$fixture" mv lib/core.sh runtime/tests/core.sh ;;
    out-of-test)
      mkdir -p "$fixture/runtime/data"
      git -C "$fixture" mv payload/tests/data.conf runtime/data/data.conf ;;
    *) echo "unknown fixture edit $fixture_edit" >&2; exit 1 ;;
  esac
  git -C "$fixture" add -A
  git -C "$fixture" commit -q -m "$label"
  ci_err="$(env -u ORCH_SIZE_RENDER_ROOTS ORCH_SIZE_TEST_PATHS="$fixture_globs" \
    "$CHANGE_SCOPE" --repo "$fixture" --event pull_request --base "$fixture_base" \
    --head HEAD 2>&1 >/dev/null)" || true
  assert_eq "$label, in CI" "$expected" "$(printf '%s\n' "$ci_err" | sed -n '/^class: /p')"
  lane_err="$(env -u ORCH_SIZE_TEST_PATHS -u ORCH_SIZE_RENDER_ROOTS \
    "$CHANGE_SCOPE" --repo "$fixture" --event pull_request --base "$fixture_base" \
    --head HEAD 2>&1 >/dev/null)" || true
  assert_eq "$label, in a lane" "$expected" "$(printf '%s\n' "$lane_err" | sed -n '/^class: /p')"
done <<'FIXTURES'
a script within micro beside a new fixture|10|add|class: class=micro measured=true cause=production-within-micro production=10
a script within small beside a new fixture|30|add|class: class=small measured=true cause=production-within-small subsystem=runtime
a script within micro beside a render-root fixture with no source|10|unpaired-mirror|class: class=micro measured=true cause=production-within-micro production=10
a script within small beside a fixture and its render mirror|30|mirror|class: class=small measured=true cause=production-within-small subsystem=runtime
a script within small beside a fixture moved a level down|30|move|class: class=small measured=true cause=production-within-small subsystem=runtime
a script within small beside a fixture moved a level up|30|move-up|class: class=small measured=true cause=production-within-small subsystem=runtime
a script beside a production file moved into a test directory|30|into-test|class: class=standard measured=true cause=several-subsystems production=30
a script beside a test file moved out beside it|30|out-of-test|class: class=small measured=true cause=production-within-small subsystem=runtime
FIXTURES
require_rows change-scope-fixture "$fixture_rows"

# A kendex manifest alone is trivial at any size and any table, save a
# changed `sources` value or root manifest selection, a manifest TOML cannot
# read, and a manifest the repository's standard paths name.
# The edit kinds: `lines N` appends N comment lines,
# `swap FILE~A~B` replaces the one line A of FILE with B, `write FILE~TEXT`
# writes TEXT whole with printf %b.
manifest_repo="$(new_repo change-scope-manifest)"
printf 'schema = 8\n\n[install]\nmethod = "copy"\n\n[sources.cat]\nurl = "https://example.invalid/cat.git"\n' \
  >"$manifest_repo/kendex.toml"
printf 'schema = 8\nis_source_catalog = true\n' >"$manifest_repo/kendex-local.toml"
commit_paths "$manifest_repo" 'a consumer manifest' seed.txt
manifest_base="$(git -C "$manifest_repo" rev-parse HEAD)"
printf '[env]\nHARNESS_CI_STANDARD_PATHS = "kendex.toml"\n' >"$manifest_repo/kendex.settings.toml"
git -C "$manifest_repo" add -A
git -C "$manifest_repo" commit -q -m 'the repository keeps its manifest on the full run'
manifest_standard="$(git -C "$manifest_repo" rev-parse HEAD)"
git -C "$manifest_repo" checkout -q --detach "$manifest_base"
awk 'NR == 1 { print; print "is_source_catalog = true"; next } { print }' \
  "$manifest_repo/kendex.toml" >"$SANDBOX/catalog-manifest"
mv -- "$SANDBOX/catalog-manifest" "$manifest_repo/kendex.toml"
git -C "$manifest_repo" commit -qa -m 'the root selects the catalog-local manifest'
manifest_catalog="$(git -C "$manifest_repo" rev-parse HEAD)"
manifest_case() { # LABEL BASE EDIT...
  local label="$1" from_var="manifest_$2" edit file rest added
  shift 2
  git -C "$manifest_repo" checkout -q -B manifest-case "${!from_var}"
  for edit in "$@"; do
    case "$edit" in
      lines\ *)
        for ((added = 1; added <= ${edit#lines }; added++)); do printf '# note %s\n' "$added"; done \
          >>"$manifest_repo/kendex.toml" ;;
      swap\ *)
        rest="${edit#swap }" file="${rest%%~*}" rest="${rest#*~}"
        LINE="${rest%%~*}" WITH="${rest#*~}" awk '$0 == ENVIRON["LINE"] { hits++; print ENVIRON["WITH"]; next }
          { print } END { exit hits == 1 ? 0 : 3 }' "$manifest_repo/$file" >"$SANDBOX/manifest-swap" ||
          { echo "FAIL: '${rest%%~*}' does not occur once in $file" >&2; exit 1; }
        mv -- "$SANDBOX/manifest-swap" "$manifest_repo/$file" ;;
      write\ *)
        rest="${edit#write }" file="$manifest_repo/${rest%%~*}"
        mkdir -p "${file%/*}"
        printf '%b\n' "${rest#*~}" >"$file" ;;
    esac
  done
  git -C "$manifest_repo" add -A
  git -C "$manifest_repo" commit -q -m "$label"
}
# A python3 whose tomllib import fails, as a python3 older than 3.11 does:
# it runs the classifier's `-c` program after making `import tomllib` raise.
real_python3="$(command -v python3)" || { echo "FAIL: no python3 on PATH" >&2; exit 1; }
no_tomllib_bin="$SANDBOX/no-tomllib-bin"
mkdir -p "$no_tomllib_bin"
cat >"$no_tomllib_bin/python3" <<WRAPPER
#!/usr/bin/env bash
args=()
while [ "\$#" -gt 0 ]; do
  case "\$1" in
    -c) args+=(-c "import sys; sys.modules['tomllib'] = None
\$2"); shift 2; break ;;
    *) args+=("\$1"); shift ;;
  esac
done
exec "$real_python3" "\${args[@]}" "\$@"
WRAPPER
chmod +x "$no_tomllib_bin/python3"
# A python3 that fails with no answer, as a pyenv shim with no selected
# version does.
failing_python_bin="$SANDBOX/failing-python-bin"
mkdir -p "$failing_python_bin"
printf '#!/usr/bin/env bash\nexit 127\n' >"$failing_python_bin/python3"
chmod +x "$failing_python_bin/python3"
# label | base | event | edits, `;`-separated | the class line after `class: `
# | optional `no-tomllib` or `failing`, which runs the row under that python3
manifest_rows=0
while IFS='|' read -r label from event edits class python; do
  manifest_rows=$((manifest_rows + 1))
  IFS=';' read -r -a manifest_edits <<<"$edits"
  manifest_case "$label" "$from" "${manifest_edits[@]}"
  from_var="manifest_$from"
  python_path=""
  case "$python" in
    no-tomllib) python_path="$no_tomllib_bin:" ;;
    failing) python_path="$failing_python_bin:" ;;
  esac
  err="$(env -u HARNESS_CI_TRIVIAL_PATHS -u ORCH_SIZE_TEST_PATHS -u ORCH_SIZE_RENDER_ROOTS \
    PATH="$python_path$PATH" \
    "$CHANGE_SCOPE" --repo "$manifest_repo" --event "$event" --base "${!from_var}" \
    --head HEAD 2>&1 >/dev/null)" || true
  assert_eq "$label" "$class" "$(sed -n 's/^class: //p' <<<"$err")"
done <<ROWS
a consumer manifest edit|base|merge_group|lines 2|class=trivial measured=true cause=quick-files files=kendex.toml lines=2
a consumer manifest edit past the small ceiling|base|pull_request|lines 151|class=trivial measured=true cause=quick-files files=kendex.toml lines=151
an install table edit|base|pull_request|swap kendex.toml~method = "copy"~method = "symlink"|class=trivial measured=true cause=quick-files files=kendex.toml lines=2
a source catalog manifest edit|base|pull_request|swap kendex-local.toml~is_source_catalog = true~is_source_catalog = false|class=trivial measured=true cause=quick-files files=kendex-local.toml lines=2
the root disables catalog-local selection|catalog|pull_request|swap kendex.toml~is_source_catalog = true~is_source_catalog = false|class=standard measured=true cause=manifest-sources path=kendex.toml
the root drops catalog-local selection|catalog|pull_request|swap kendex.toml~is_source_catalog = true~# Use the root manifest|class=standard measured=true cause=manifest-sources path=kendex.toml
a manifest beside JSON settings and Markdown|base|pull_request|lines 2;write .vscode/settings.json~{};write docs/guide.md~# Guide|class=trivial measured=true cause=quick-files files=.vscode/settings.json,kendex.toml lines=4
a manifest the repository's standard paths name|standard|merge_group|lines 2|class=standard measured=true cause=repository-standard-path path=kendex.toml glob=kendex.toml
a sources value the head changes|base|merge_group|swap kendex.toml~url = "https://example.invalid/cat.git"~url = "https://example.invalid/other.git"|class=standard measured=true cause=manifest-sources path=kendex.toml
a sources table the head adds to a catalog manifest|base|merge_group|write kendex-local.toml~schema = 8\nis_source_catalog = true\n\n[sources.extra]\nurl = "https://example.invalid/extra.git"|class=standard measured=true cause=manifest-sources path=kendex-local.toml
a sources value spelled as a dotted key|base|merge_group|write kendex.toml~schema = 8\nsources.cat.url = "https://example.invalid/other.git"\n\n[install]\nmethod = "copy"|class=standard measured=true cause=manifest-sources path=kendex.toml
a sources table moved with its value kept|base|merge_group|write kendex.toml~schema = 8\n\n[sources.cat]\nurl = "https://example.invalid/cat.git"\n\n[install]\nmethod = "copy"|class=trivial measured=true cause=quick-files files=kendex.toml lines=6
a head manifest TOML cannot read|base|merge_group|lines 2;write kendex-local.toml~schema = = 8|class=standard measured=false cause=manifest-sources-unreadable path=kendex-local.toml detail=manifest-parse-failed
a manifest under a python3 with no tomllib|base|merge_group|swap kendex.toml~url = "https://example.invalid/cat.git"~url = "https://example.invalid/other.git"|class=standard measured=false cause=manifest-sources-unreadable path=kendex.toml detail=tomllib-absent|no-tomllib
a manifest under a python3 that fails with no answer|base|merge_group|swap kendex.toml~url = "https://example.invalid/cat.git"~url = "https://example.invalid/other.git"|class=standard measured=false cause=manifest-sources-unreadable path=kendex.toml detail=python3-failed|failing
an install record beside the manifest|base|merge_group|lines 2;write .kendex-lock.json~{}|class=standard measured=true cause=excluded-path path=.kendex-lock.json glob=.kendex-lock.json
a push event|base|push|lines 2|class=standard measured=false cause=unsupported-event event=push
ROWS
require_rows change-scope-manifest "$manifest_rows"

# The render rows the issue names, built from a REAL render rather than a stub
# exit code. The consumer's manifest carries its own project instructions, so
# every SKILL.md it renders holds a block no catalog file has: the bytes the
# class must be read from are the consumer's, and a classifier comparing with
# catalog bytes answers standard on the first row.
#
# The rows here: a pure refresh, which answers `render` from the positions
# the passing rows print, and that refresh with one rendered file
# hand-edited, which is refused at the proof.
#
# The rows are skipped, loudly and by name, only where no kendex binary can
# render them. They are never passed without one. A runner that was told to
# carry one says so in HARNESS_CI_REQUIRE_KENDEX, and there the missing binary
# is a failure rather than a skip: this repository's own CI is always that
# runner, and a skip taken there would prove the section on no machine at all.
#
# In kendex's own source tree the rows judge the kendex that tree builds, not
# whichever install is on PATH: a branch that changes what kendex renders
# answers to its own render, and an older install would refuse rows the
# branch passes. So there the suite builds kendex-cli from the tree, as the
# `rest` shard does ahead of it (where the build is a no-op), and runs that
# binary in place of the one on PATH. The build is taken only where a kendex
# is on PATH, so a runner that carries none keeps its skip rather than paying
# a cold build. A build that fails is a failure, never a fallback to the
# install: that install is the judge this section must not stand.
# The released-package leg sets KENDEX_RELEASE_TEST=1 to keep its supplied
# engine; it is the additional compatibility run, not the renderer proof.
kendex_tree="$(cd "$TEST_DIR/../../.." && pwd)"
source "$TEST_DIR/../../harness-ci/tests/lib/kendex-engine.sh"
hci_test_engine "$kendex_tree" "$SANDBOX" || FAIL=$((FAIL + 1))
if [ "$checkout_kendex" = unbuilt ]; then
  :
elif ! command -v kendex >/dev/null 2>&1; then
  if [ -n "${HARNESS_CI_REQUIRE_KENDEX:-}" ]; then
    printf '  FAIL: HARNESS_CI_REQUIRE_KENDEX is set and no kendex is on PATH\n' >&2
    FAIL=$((FAIL + 1))
  else
    printf '  SKIP: the customized-consumer render rows need a kendex binary on PATH\n'
  fi
else
  if [ -n "$checkout_kendex" ]; then
    assert_eq "in kendex's source tree the render rows run the kendex it builds" \
      "$SANDBOX/checkout-bin/kendex" "$(command -v kendex)"
  fi
  render_home="$SANDBOX/render-home"
  catalog="$render_home/catalog"
  consumer="$render_home/dev/app"
  mkdir -p "$catalog/skills/demo" "$catalog/skills/second" "$consumer"
  legacy="$catalog/skills/bot-instructions"
  cp -R "$REVIEW_PREDECESSOR_FIXTURE" "$legacy"
  cp -R "$REVIEW_SETTINGS_PACKAGE/scripts/lib" "$legacy/scripts/lib"
  cp "$REVIEW_SETTINGS_PACKAGE/scripts/bot-instructions" "$legacy/scripts/bot-instructions"
  cp "$REVIEW_SETTINGS_PACKAGE/schemas/repo-toml.md" "$legacy/schemas/repo-toml.md"
  chmod +x "$legacy/scripts/bot-instructions"

  # kendex reaches this sandbox alone: its home, its caches and its state are
  # all under SANDBOX, so the suite never writes the developer's own install.
  # An independent fixture cannot inherit the launcher's lane identity.
  # A failed call names itself. The output is captured rather than discarded
  # and every call is checked: with the output dropped under `set -e`, a runner
  # whose kendex lacks a flag this section passes died at exit 2 with no FAIL
  # row and nothing in the log saying which call it was. The rows after a
  # failed install or refresh would judge a tree that was never built, so the
  # suite reports and stops here instead of running them.
  kendex_here() { # WORKDIR ARGS...
    local where="$1" status=0
    shift
    (cd -- "$where" && env -i PATH="$PATH" SystemRoot="${SystemRoot:-}" \
      TMPDIR="${TMPDIR:-$SANDBOX}" HOME="$render_home" KENDEX_REAL_HOME=1 \
      XDG_CONFIG_HOME="$render_home/.config" \
      XDG_CACHE_HOME="$render_home/.cache" \
      XDG_DATA_HOME="$render_home/.local/share" \
      KENDEX_BACKGROUND_REFRESH=off kendex "$@") \
      >"$SANDBOX/kendex-call" 2>&1 || status=$?
    if [ "$status" -ne 0 ]; then
      printf '  FAIL: kendex %s exited %d, run in %s\n' "$*" "$status" "$where" >&2
      sed 's/^/    /' "$SANDBOX/kendex-call" >&2
      printf '    kendex on PATH: %s\n' "$(first_line "$(kendex --version 2>&1)")" >&2
      FAIL=$((FAIL + 1))
      report change-scope || true
      exit 1
    fi
  }
  # The classifier's own kendex run needs the same home: the source mirror the
  # render proof re-resolves against was fetched into it.
  classify_here() { # LABEL EXPECTED ARGS...
    HOME="$render_home" KENDEX_REAL_HOME=1 \
      XDG_CONFIG_HOME="$render_home/.config" \
      XDG_CACHE_HOME="$render_home/.cache" \
      XDG_DATA_HOME="$render_home/.local/share" \
      assert_class "$@"
  }
  # The reason line rather than the verdict, for a row that pins which
  # refusal answered.
  classify_stderr() { # ARGS...
    HOME="$render_home" KENDEX_REAL_HOME=1 \
      XDG_CONFIG_HOME="$render_home/.config" \
      XDG_CACHE_HOME="$render_home/.cache" \
      XDG_DATA_HOME="$render_home/.local/share" \
      "$CHANGE_SCOPE" "$@" 2>&1 >/dev/null
  }
  fixture_repo() { # DIR
    git -C "$1" init -q -b main
    git -C "$1" config gc.auto 0
    git -C "$1" config maintenance.auto false
    git -C "$1" config user.email harness-ci@example.invalid
    git -C "$1" config user.name "harness-ci tests"
  }

  cat >"$catalog/skills/demo/SKILL.md" <<'DEMO'
---
name: demo
description: a demo skill
---
# Demo

The body the catalog publishes.
DEMO
  cat >"$catalog/skills/second/SKILL.md" <<'SECOND'
---
name: second
description: a second demo skill
---
# Second

Another body the catalog publishes.
SECOND
  # The package's own suite, which a consumer render leaves out.
  mkdir -p "$catalog/skills/demo/tests"
  printf '#!/usr/bin/env bash\necho demo suite\n' >"$catalog/skills/demo/tests/demo.test.sh"
  fixture_repo "$catalog"
  git -C "$catalog" add -A
  git -C "$catalog" commit -q -m "catalog at its first source commit"

  # A source declared by URL resolves to a commit, which is what the lock
  # records and what a refresh moves forward.
  cat >"$consumer/kendex.toml" <<TOML
schema = 7

[sources.cat]
repo = "file://$catalog"

[install]
harnesses = ["claude", "codex"]
method = "copy"

[skills.demo]
source = "cat"

[skills.second]
source = "cat"

[skill-instructions]
all = "This consumer answers to its own rules, not the catalog's."
TOML
  printf '[env]\nDEMO_SETTING = "one"\n' >"$consumer/kendex.settings.toml"
  printf '# app\n\nThe consumer.\n' >"$consumer/AGENTS.md"
  fixture_repo "$consumer"
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "the consumer before kendex"
  kendex_here "$consumer" refresh --scope project -y --leave
  kendex_here "$consumer" apply -y --leave
  kendex_here "$consumer" refresh --scope project -y --leave
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "the consumer with kendex installed"
  consumer_base="$(git -C "$consumer" rev-parse HEAD)"
  cp -R "$render_home/.cache/kendex" "$SANDBOX/base-source-cache"

  # The render carries the consumer's own instructions, which the catalog file
  # does not. Without this the catalog-byte inverse below would pass by
  # accident, and the whole section would prove nothing.
  rendered="$consumer/.claude/skills/demo/SKILL.md"
  assert_eq "the consumer's render is not the catalog's bytes" "differs" \
    "$(cmp -s "$rendered" "$catalog/skills/demo/SKILL.md" && echo same || echo differs)"
  assert_eq "the install record holds both skills for both harnesses" "4" \
    "$(jq -r '[.entries | keys[] | select(startswith("skill:"))] | length' \
      "$consumer/.kendex-lock.json")"
  assert_eq "the render carries no tests/ and the inventory lists none" "absent 0" \
    "$([ -e "$consumer/.claude/skills/demo/tests" ] && echo present || echo absent) $(
      jq '[.[] | select(test("/tests/"))] | length' "$consumer/.kendex-generated.json")"

  # A newer source commit, and the refresh that brings it in.
  printf '\nA paragraph the catalog added later.\n' >>"$catalog/skills/demo/SKILL.md"
  printf 'A file installed by the refreshed package.\n' >"$catalog/skills/demo/added.md"
  git -C "$catalog" add -A
  git -C "$catalog" commit -q -m "catalog at a newer source commit"
  git -C "$consumer" checkout -q -B refreshed "$consumer_base"
  kendex_here "$consumer" refresh --scope project -y --leave
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "kendex refresh"

  # Priming, the way the fourth shape in ../references/wiring.md draws it for
  # a consumer. The mirror goes first so the rows below prove what the priming
  # step buys rather than what the install left behind, and `kendex source
  # refresh` is run from OUTSIDE the classify call, exactly where that shape
  # runs it.
  rm -rf -- "${render_home:?}/.cache/kendex"
  classify_here "no mirror, no proof" standard \
    --repo "$consumer" --event pull_request --base "$consumer_base" --head HEAD
  cp -R "$SANDBOX/base-source-cache" "$render_home/.cache/kendex"
  missing_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head HEAD)"
  assert_eq 'a mirror behind the recorded head names its source refresh remedy' \
    'class=standard measured=false cause=source-mirror-missing verb=source operation=refresh verifier=path' \
    "$(printf '%s\n' "$missing_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"
  kendex_here "$consumer" source refresh
  assert_eq "the priming step left the judged tree exactly as committed" "" \
    "$(git -C "$consumer" status --porcelain)"
  refresh_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head HEAD)"
  assert_eq "the refresh gains the package file in its inventory" true \
    "$(git -C "$consumer" show "$consumer_base:.kendex-generated.json" | jq --slurpfile head "$consumer/.kendex-generated.json" \
      'index(".claude/skills/demo/added.md") == null and ($head[0] | index(".claude/skills/demo/added.md") != null)')"
  assert_eq "a refresh adding an .agents render installs prerequisites" render_candidate=true \
    "$(classify --mode render-candidate --repo "$consumer" --event pull_request --base "$consumer_base" --head HEAD)"
  assert_eq "the new .agents render is a real rendered file in the inventory" true \
    "$(jq 'index(".agents/skills/demo/added.md") != null' "$consumer/.kendex-generated.json")"
  assert_verdict "default ownership gain remains fail-closed on a real refresh" false \
    --repo "$consumer" --event pull_request --base "$consumer_base" --head HEAD
  assert_eq "a customized consumer's pure refresh is a render" \
    "class=render measured=true cause=renders-match-their-sources" \
    "$(printf '%s\n' "$refresh_err" | sed -n 's/^class: //p')"
  # The adjacent schema step must preserve every render input.
  git -C "$consumer" checkout -q -B schema-base refreshed
  python3 - "$consumer/kendex.toml" <<'OLD_SCHEMA'
from pathlib import Path
import sys

path = Path(sys.argv[1])
before = path.read_bytes()
assert before.startswith(b"schema = 8\n")
path.write_bytes(before.replace(b"schema = 8\n", b"schema = 7\n", 1))
OLD_SCHEMA
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m 'the consumer on schema 7'
  schema_base="$(git -C "$consumer" rev-parse HEAD)"
  git -C "$consumer" checkout -q -B schema-refreshed
  kendex_here "$consumer" refresh --scope project -y --leave
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m 'kendex refresh migrates the schema'
  schema_head="$(git -C "$consumer" rev-parse HEAD)"
  assert_eq "a real schema-only refresh changes only the root manifest" kendex.toml \
    "$(git -C "$consumer" diff --name-only "$schema_base" "$schema_head")"
  assert_verdict "a real schema-only refresh passes harness mode" true \
    --repo "$consumer" --event pull_request --base "$schema_base" --head "$schema_head"
  schema_refresh_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$schema_base" --head "$schema_head")"
  assert_eq "a real refresh from schema 7 keeps its render class" \
    'class=render measured=true cause=renders-match-their-sources' \
    "$(printf '%s\n' "$schema_refresh_err" | sed -n 's/^class: //p')"
  schema_candidate="$(classify --mode render-candidate --repo "$consumer" \
    --event pull_request --base "$schema_base" --head HEAD)"
  assert_eq "the schema refresh installs proof prerequisites" render_candidate=true "$schema_candidate"
  assert_eq "the real refresh reports its schema step" \
    'schema-bump: path=kendex.toml from=7 to=8' \
    "$(printf '%s\n' "$schema_refresh_err" | sed -n '/^schema-bump: /p')"
  assert_eq "the schema-only proof weighs the resolved head" "head-rev: $schema_head" \
    "$(printf '%s\n' "$schema_refresh_err" | sed -n '/^head-rev: /p')"
  assert_eq "the schema-only refresh runs a populated clean head proof" true \
    "$(printf '%s\n' "$schema_refresh_err" | grep -E '^render-proof: checked=[1-9][0-9]* failed=0$' >/dev/null && echo true || echo false)"
  # A dirty render must not replace the committed head during schema-only proof.
  printf '\nAn uncommitted render edit.\n' >>"$rendered"
  classify_here "the schema-only proof ignores an uncommitted render" render \
    --repo "$consumer" --event pull_request --base "$schema_base" --head "$schema_head"
  git -C "$consumer" restore -- .claude/skills/demo/SKILL.md
  git -C "$consumer" checkout -q -B schema-and-instructions schema-refreshed
  python3 - "$consumer/kendex.toml" <<'MANIFEST_EDIT'
from pathlib import Path
import sys

path = Path(sys.argv[1])
before = path.read_bytes()
original = b'This consumer answers to its own rules, not the catalog\'s.'
assert before.count(original) == 1
path.write_bytes(before.replace(original, b'This consumer has changed instructions.', 1))
MANIFEST_EDIT
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m 'schema step and changed instructions'
  schema_edit_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$schema_base" --head HEAD)"
  assert_eq "a real schema refresh with changed instructions is trivial" \
    'class=trivial measured=true cause=quick-files files=kendex.toml lines=4' \
    "$(printf '%s\n' "$schema_edit_err" | sed -n 's/^class: //p')"
  git -C "$consumer" checkout -q refreshed
  assert_eq "and a record the catalog has not moved past trails nothing" "" \
    "$(printf '%s\n' "$refresh_err" | sed -n '/^render-stale: /p')"
  git -C "$consumer" checkout -q -B unknown-source refreshed
  jq '.entries |= with_entries(.value.sourceCommit = "0000000000000000000000000000000000000000")' \
    "$consumer/.kendex-lock.json" >"$SANDBOX/unknown-source-lock"
  mv "$SANDBOX/unknown-source-lock" "$consumer/.kendex-lock.json"
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m 'record names a commit the source never held'
  kendex_here "$consumer" source refresh
  unknown_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head HEAD)"
  assert_eq 'a commit the source never held remains a source-mirror refusal after refresh' \
    'class=standard measured=false cause=source-mirror-missing verb=source operation=refresh verifier=path' \
    "$(printf '%s\n' "$unknown_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"
  git -C "$consumer" checkout -q refreshed

  # Optional real released executables prove the compatibility boundary.
  # The fixture above is made by the newer engine on PATH, not by either
  # verifier. Missing binaries never print a passing compatibility row.
  if [ -n "${HARNESS_CI_RELEASED_KENDEX:-}" ] && [ -n "${HARNESS_CI_OLD_KENDEX:-}" ]; then
    [ -x "$HARNESS_CI_RELEASED_KENDEX" ] && [ -x "$HARNESS_CI_OLD_KENDEX" ] || exit 1
    release_err="$(PATH="${HARNESS_CI_RELEASED_KENDEX%/*}:$PATH" classify_stderr \
      --repo "$consumer" --event pull_request --base "$consumer_base" --head HEAD)"
    assert_eq "the latest release proves a newer-engine head lock and render" \
      "class=render measured=true cause=renders-match-their-sources" \
      "$(printf '%s\n' "$release_err" | sed -n 's/^class: //p')"
    old_err="$(PATH="${HARNESS_CI_OLD_KENDEX%/*}:$PATH" classify_stderr \
      --repo "$consumer" --event pull_request --base "$consumer_base" --head HEAD)"
    assert_eq "must-fail: the fixed old build refuses that newer head lock" \
      "class=standard measured=false cause=verify-refused verifier=path" \
      "$(printf '%s\n' "$old_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"
  fi

  # A head inventory can claim a new product file. This buys prerequisites
  # only; the real verifier rejects the forged inventory and grants no skip.
  git -C "$consumer" checkout -q -B claimed-product refreshed
  mkdir -p "$consumer/runtime"
  printf 'product configuration\n' >"$consumer/runtime/new.conf"
  jq '. + ["runtime/new.conf"] | sort' "$consumer/.kendex-generated.json" >"$SANDBOX/claimed-inventory"
  mv "$SANDBOX/claimed-inventory" "$consumer/.kendex-generated.json"
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "claim product as generated"
  assert_eq "a planted product claim gets prerequisites only" render_candidate=true \
    "$(classify --mode render-candidate --repo "$consumer" --event pull_request --base "$consumer_base" --head HEAD)"
  assert_verdict "must-fail: a planted product claim grants no direct harness waiver" false \
    --repo "$consumer" --event pull_request --base "$consumer_base" --head HEAD
  product_err="$(classify_stderr --repo "$consumer" --event pull_request --base "$consumer_base" --head HEAD)"
  assert_eq "must-fail: the real verifier refuses the planted product claim" \
    "class=standard measured=false cause=verify-refused verifier=path" \
    "$(printf '%s\n' "$product_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"
  git -C "$consumer" checkout -q refreshed

  # The refresh that drops a package's tests/ from a consumer that a kendex
  # rendering them had written: the base carries the suite in the skill's
  # tree and the inventory, and the head is the tree this kendex renders,
  # which removes both. The base is laid by hand because no kendex this suite
  # runs renders tests/; the head is what `kendex refresh` wrote above. The
  # removed paths are listed at the base, so harness-only reads them as
  # generated. The base record names the skill's tree among the paths it
  # wrote, so verify's base_owned holds the dropped suite under that tree and
  # grants the deletion.
  git -C "$consumer" checkout -q -B carried-tests refreshed
  mkdir -p "$consumer/.claude/skills/demo/tests"
  cp "$catalog/skills/demo/tests/demo.test.sh" "$consumer/.claude/skills/demo/tests/demo.test.sh"
  jq '. + [".claude/skills/demo/tests/demo.test.sh"] | sort' \
    "$consumer/.kendex-generated.json" >"$SANDBOX/carried-inventory"
  mv "$SANDBOX/carried-inventory" "$consumer/.kendex-generated.json"
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "a consumer whose render carried the package's tests"
  carried_base="$(git -C "$consumer" rev-parse HEAD)"
  git -C "$consumer" rm -q .claude/skills/demo/tests/demo.test.sh
  git -C "$consumer" checkout -q refreshed -- .kendex-generated.json
  git -C "$consumer" commit -q -m "kendex refresh drops the package's tests"
  assert_eq "the drop changes the suite and the inventory alone" \
    ".claude/skills/demo/tests/demo.test.sh .kendex-generated.json" \
    "$(git -C "$consumer" diff --name-only "$carried_base" HEAD | tr '\n' ' ' | sed 's/ $//')"
  carried_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$carried_base" --head HEAD)"
  assert_eq "a refresh that drops rendered tests/ under a tree the base record owned is a render" \
    "class=render measured=true cause=renders-match-their-sources" \
    "$(printf '%s\n' "$carried_err" | sed -n 's/^class: //p')"
  git -C "$consumer" checkout -q refreshed

  # A priming step that writes into the checkout would be weighing its own
  # repair rather than the commit, had the proof run there. It runs in a
  # private checkout of --head, so nothing uncommitted reaches it, untracked
  # content included: that is the shape a branch that DELETED a render leaves
  # behind after an install pass puts it back.
  printf 'a file no commit holds\n' >"$consumer/.claude/skills/second/spare.md"
  dirty_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head HEAD)"
  assert_eq "uncommitted content in the judged checkout is never weighed" \
    "class=render measured=true cause=renders-match-their-sources" \
    "$(printf '%s\n' "$dirty_err" | sed -n 's/^class: //p')"
  rm -- "$consumer/.claude/skills/second/spare.md"

  # An armed consumer, the shape every checkout with the commit chain armed
  # through kendex has. The record sits in the judged checkout's git
  # directory, where kendex verify would run the armed package's checker out
  # of the judged tree; the proof's own checkout carries none, so the pure
  # refresh is still a render. The hand-edit row below is its must-fail
  # control, run on the same armed checkout.
  mkdir -p "$consumer/.git/kendex/armed/commit-guards"
  : >"$consumer/.git/kendex/armed/commit-guards/-record"
  armed_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head HEAD)"
  assert_eq "an armed consumer's pure refresh is a render" \
    "class=render measured=true cause=renders-match-their-sources" \
    "$(printf '%s\n' "$armed_err" | sed -n 's/^class: //p')"

  # The same refresh with one rendered file hand-edited. There is no sibling
  # row for a hand edit whose install record was recomputed to agree with it:
  # `kendex apply --record-existing` refuses to record bytes that are not the
  # source's render, so no kendex writes such a record, and writing one here
  # would mean a second copy of the hasher in this file. The proof does not
  # read the recorded hash in any case — verify compares the bytes on disk
  # with a fresh render, which is what this row pins.
  git -C "$consumer" checkout -q -B hand-edited HEAD
  printf '\nA line no render produced.\n' >>"$rendered"
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "a hand edit inside a render"
  hand_edit_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head HEAD)"
  assert_eq "a hand edit inside that refresh, in the armed consumer, is not a render" \
    "class=standard measured=false cause=verify-refused verifier=path" \
    "$(printf '%s\n' "$hand_edit_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"
  rm -rf -- "${consumer:?}/.git/kendex"

  # The proof weighs --head wherever the judged checkout sits. Sitting at the
  # pure refresh, whose renders verify clean against the primed mirror, the
  # hand edit at --head is still refused; sitting at the hand edit, the pure
  # refresh at --head is still a render.
  hand_edited="$(git -C "$consumer" rev-parse HEAD)"
  git -C "$consumer" checkout -q --detach refreshed
  elsewhere_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head "$hand_edited")"
  assert_eq "a checkout at the pure refresh has verify weigh the hand edit at --head" \
    "class=standard measured=false cause=verify-refused verifier=path" \
    "$(printf '%s\n' "$elsewhere_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"
  git -C "$consumer" checkout -q hand-edited
  elsewhere_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head refreshed)"
  assert_eq "and a checkout at the hand edit has verify weigh the refresh at --head" \
    "class=render measured=true cause=renders-match-their-sources" \
    "$(printf '%s\n' "$elsewhere_err" | sed -n 's/^class: //p')"

  # The de-listing half of the chain KEN-1637's security finding walks, on the
  # real binary: a commit that drops one render from the inventory and its
  # entry from the record, and nothing else. `kendex verify` fails it at the
  # inventory row and names the declaration the record no longer holds, so
  # the chain closes at its first step: the commit never buys the class.
  git -C "$consumer" checkout -q -B de-listed refreshed
  jq 'map(select(. != ".claude/skills/second/SKILL.md"))' \
    "$consumer/.kendex-generated.json" >"$SANDBOX/de-listed-inventory"
  mv "$SANDBOX/de-listed-inventory" "$consumer/.kendex-generated.json"
  jq 'del(.entries."skill:second:claude")' "$consumer/.kendex-lock.json" \
    >"$SANDBOX/de-listed-lock"
  mv "$SANDBOX/de-listed-lock" "$consumer/.kendex-lock.json"
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "a de-listing that touches bookkeeping alone"
  assert_eq "the de-listing changed nothing but the two bookkeeping files" \
    ".kendex-generated.json .kendex-lock.json" \
    "$(git -C "$consumer" diff --name-only refreshed HEAD | tr '\n' ' ' |
      sed 's/ $//')"
  de_listed_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base refreshed --head HEAD)"
  assert_eq "a de-listing that touches bookkeeping alone is refused at the proof" \
    "class=standard measured=false cause=verify-refused verifier=path" \
    "$(printf '%s\n' "$de_listed_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"
  assert_eq "and the proof names the path the inventory de-lists" \
    "1" \
    "$(grep -c 'de-lists .claude/skills/second/SKILL.md' <<<"$de_listed_err")"
  # The other half of that chain, as it measures: a commit cut from the
  # de-listing that hand edits the path the de-listing dropped. That path is
  # in the inventory at neither endpoint, so harness-only calls it product
  # source and the diff is measured: a SKILL.md is Markdown, which takes the
  # trivial rule at any size, while the de-listing that precedes it is
  # refused the render class above.
  git -C "$consumer" checkout -q -B de-listed-edited de-listed
  printf '\nA LINE NO RENDER PRODUCED.\n' \
    >>"$consumer/.claude/skills/second/SKILL.md"
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "a hand edit to the de-listed path"
  de_listed_edit_err="$(classify_stderr --repo "$consumer" \
    --event pull_request --base de-listed --head HEAD)"
  assert_eq "a hand edit to a de-listed path measures as product code after a refused de-listing" \
    "class: class=trivial measured=true cause=documentation-paths lines=2" \
    "$(printf '%s\n' "$de_listed_edit_err" | grep '^class: ')"

  # A refresh can replace only a stale bot output while the installed package
  # and its record stay current. The old summary produces the base's stale
  # file; the declared summary is restored before that base is committed.
  bot_consumer="$render_home/dev/bot-app"
  mkdir -p "$bot_consumer"
  cat >"$bot_consumer/kendex.toml" <<TOML
schema = 7

[sources.cat]
repo = "file://$catalog"

[install]
harnesses = ["claude"]
method = "copy"

[skills.bot-instructions]
source = "cat"

[bot-instructions]
schema = 1

[bot-instructions.repo]
name = "bot-app"
summary = "The previous project summary."

[bot-instructions.bots]
codex = true
copilot = true
TOML
  printf '# Bot app\n\n## Code Review Rules\n' >"$bot_consumer/AGENTS.md"
  fixture_repo "$bot_consumer"
  git -C "$bot_consumer" add -A
  git -C "$bot_consumer" commit -q -m "the bot consumer before kendex"
  kendex_here "$bot_consumer" apply -y --leave
  bot_launcher="$bot_consumer/.claude/skills/bot-instructions/scripts/bot-instructions"
  "$bot_launcher" adopt --repo "$bot_consumer" >"$SANDBOX/bot-adopt" 2>&1
  kendex_here "$bot_consumer" bot-instructions-render
  assert_eq "the old bot manifest has exactly one summary to replace" 1 \
    "$(grep -cF 'The previous project summary.' "$bot_consumer/kendex.toml")"
  sed 's/The previous project summary\./The current project summary./' \
    "$bot_consumer/kendex.toml" >"$SANDBOX/bot-manifest"
  assert_eq "the declared bot summary differs from the stale render input" differs \
    "$(cmp -s "$SANDBOX/bot-manifest" "$bot_consumer/kendex.toml" && echo same || echo differs)"
  mv "$SANDBOX/bot-manifest" "$bot_consumer/kendex.toml"
  git -C "$bot_consumer" add -A
  git -C "$bot_consumer" commit -q -m "a current install with stale bot instructions"
  bot_base="$(git -C "$bot_consumer" rev-parse HEAD)"
  kendex_here "$bot_consumer" bot-instructions-render
  git -C "$bot_consumer" add -A
  git -C "$bot_consumer" commit -q -m "re-render the copilot instructions"
  assert_eq "the bot refresh changes only the copilot instructions" \
    ".github/copilot-instructions.md" \
    "$(git -C "$bot_consumer" diff --name-only "$bot_base" HEAD)"
  bot_render_head="$(git -C "$bot_consumer" rev-parse HEAD)"
  printf '\nA rule the renderer did not produce.\n' \
    >>"$bot_consumer/.github/copilot-instructions.md"
  git -C "$bot_consumer" add -A
  git -C "$bot_consumer" commit -q -m "a hand edit to the copilot instructions"

  bot_verify_status=0
  (cd -- "$bot_consumer" && env -i PATH="$PATH" SystemRoot="${SystemRoot:-}" \
    TMPDIR="${TMPDIR:-$SANDBOX}" HOME="$render_home" KENDEX_REAL_HOME=1 \
    XDG_CONFIG_HOME="$render_home/.config" \
    XDG_CACHE_HOME="$render_home/.cache" \
    XDG_DATA_HOME="$render_home/.local/share" \
    KENDEX_BACKGROUND_REFRESH=off kendex verify --scope project --json \
      --bot-instructions-from "$REVIEW_SETTINGS_PACKAGE") \
    >"$SANDBOX/bot-verify.json" 2>"$SANDBOX/bot-verify.stderr" || bot_verify_status=$?
  assert_eq "trusted verify exits nonzero for edited bot instructions" false \
    "$([ "$bot_verify_status" -eq 0 ] && echo true || echo false)"
  assert_eq "trusted verify reports clean=false for edited bot instructions" false \
    "$(jq -r '.clean' "$SANDBOX/bot-verify.json")"
  assert_eq "trusted verify reports one failed bot row with no ownership positions" true \
    "$(jq '[.rows[] | select(.kind == "bot-instructions")] |
      length == 1 and .[0].state == "failed" and (.[0].positions | length) == 0' \
      "$SANDBOX/bot-verify.json")"

  # Replay the real producer's refresh onto a base with a repository policy.
  # The setting stays unchanged across that diff, so render ownership cannot
  # choose the class of a declared path. Both successful render routes use it.
  render_policy_head="$(git -C "$consumer" rev-parse refreshed)"
  render_policy_rows=0
  while IFS='|' read -r label fixture base_name head_name declared expected; do
    render_policy_rows=$((render_policy_rows + 1))
    policy_repo="${!fixture}"
    policy_base="${!base_name}"
    policy_head="${!head_name}"
    if [ "$declared" != undeclared ]; then
      git -C "$policy_repo" checkout -q -B render-policy "$policy_base"
      if [ ! -f "$policy_repo/kendex.settings.toml" ]; then
        printf '[env]\n' >"$policy_repo/kendex.settings.toml"
      fi
      printf 'HARNESS_CI_STANDARD_PATHS = "%s"\n' "$declared" \
        >>"$policy_repo/kendex.settings.toml"
      git -C "$policy_repo" add -A
      git -C "$policy_repo" commit -q -m "repository policy before the refresh"
      policy_base="$(git -C "$policy_repo" rev-parse HEAD)"
      git -C "$policy_repo" cherry-pick "$policy_head" >"$SANDBOX/policy-pick" 2>&1
      policy_head="$(git -C "$policy_repo" rev-parse HEAD)"
    fi
    for policy_event in pull_request merge_group; do
      policy_err="$(classify_stderr --repo "$policy_repo" \
        --event "$policy_event" --base "$policy_base" --head "$policy_head")"
      assert_eq "$label on $policy_event" "$expected" \
        "$(sed -n 's/^class: //p' <<<"$policy_err")"
    done
  done <<'POLICIES'
a real ownership gain without a declaration remains render|consumer|consumer_base|render_policy_head|undeclared|class=render measured=true cause=renders-match-their-sources
an empty declaration leaves the real ownership gain render|consumer|consumer_base|render_policy_head||class=render measured=true cause=renders-match-their-sources
a miss leaves the real ownership gain render|consumer|consumer_base|render_policy_head|runtime/*|class=render measured=true cause=renders-match-their-sources
a declared real rendered skill always takes standard|consumer|consumer_base|render_policy_head|.agents/skills/demo/* .claude/skills/demo/*|class=standard measured=true cause=repository-standard-path path=.agents/skills/demo/SKILL.md glob=.agents/skills/demo/*
a real bot refresh without a declaration is trivial|bot_consumer|bot_base|bot_render_head|undeclared|class=trivial measured=true cause=documentation-paths lines=2
an empty declaration leaves the real bot refresh trivial|bot_consumer|bot_base|bot_render_head||class=trivial measured=true cause=documentation-paths lines=2
a miss leaves the real bot refresh trivial|bot_consumer|bot_base|bot_render_head|runtime/*|class=trivial measured=true cause=documentation-paths lines=2
a declared real bot output always takes standard|bot_consumer|bot_base|bot_render_head|.github/copilot-instructions.md|class=standard measured=true cause=repository-standard-path path=.github/copilot-instructions.md glob=.github/copilot-instructions.md
POLICIES
  require_rows change-scope-render-policy "$render_policy_rows"
  git -C "$consumer" checkout -q refreshed

  # The catalog moves on after the refresh is pushed, and the runner's mirror
  # with it. The refresh is weighed at the commits its record names, so it is
  # still a render, and the log names the source it trails. The hand edit on
  # the same moved catalog is this row's must-fail control: files that differ
  # from their record still refuse.
  refreshed_at="$(git -C "$catalog" rev-parse HEAD)"
  printf '\nA paragraph the catalog added after the refresh.\n' \
    >>"$catalog/skills/demo/SKILL.md"
  git -C "$catalog" add -A
  git -C "$catalog" commit -q -m "catalog past the refresh"
  catalog_tip="$(git -C "$catalog" rev-parse HEAD)"
  kendex_here "$consumer" source refresh
  behind_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head refreshed)"
  assert_eq "a refresh the catalog moved past is still a render" \
    "class=render measured=true cause=renders-match-their-sources" \
    "$(printf '%s\n' "$behind_err" | sed -n 's/^class: //p')"
  assert_eq "and the log names the source the render trails" \
    "render-stale: source=cat recorded=$refreshed_at resolved=$catalog_tip" \
    "$(printf '%s\n' "$behind_err" | grep '^render-stale: ')"
  hand_behind_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base "$consumer_base" --head hand-edited)"
  assert_eq "a hand edit the catalog moved past is still refused" \
    "class=standard measured=false cause=verify-refused verifier=path" \
    "$(printf '%s\n' "$hand_behind_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"

  # A branch that puts the older install back, record and renders together,
  # renders clean at its own commits; the base's record is the floor that
  # refuses it the class.
  git -C "$consumer" checkout -q -B rolled-back refreshed
  git -C "$consumer" checkout -q "$consumer_base" -- .
  git -C "$consumer" add -A
  git -C "$consumer" commit -q -m "the older install put back"
  rolled_back_err="$(classify_stderr --repo "$consumer" --event pull_request \
    --base refreshed --head HEAD)"
  assert_eq "a record rewritten back past the base's is not a render" \
    "class=standard measured=false cause=verify-refused verifier=path" \
    "$(printf '%s\n' "$rolled_back_err" | sed -n 's/^class: \(.*\) version=[^ ]*$/\1/p')"
fi

report change-scope
