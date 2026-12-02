# shellcheck shell=bash
# Consumer refresh fixtures mirror the release tree and install sibling skills.
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf '  ok    %s\n' "$1"; }
bad() {
  FAIL=$((FAIL + 1))
  printf '  FAIL  %s\n' "$1"
  [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/        /'
  return 0
}

PRISTINE="$TMP/pristine"
mkdir -p "$PRISTINE/.agents/skills" "$PRISTINE/.github/workflows" "$PRISTINE/docs"
SKILLS_DIR="$REFRESH_DIR/../skills"
cp -R "$SKILLS_DIR/review-gate" "$PRISTINE/.agents/skills/review-gate"
cp -R "$SKILLS_DIR/harness-ci" "$PRISTINE/.agents/skills/harness-ci"
# harness-ci requires change-scope, so an install lays it beside harness-ci.
cp -R "$SKILLS_DIR/change-scope" "$PRISTINE/.agents/skills/change-scope"
printf '[env]\n' >"$PRISTINE/kendex.settings.toml"
printf '[]\n' >"$PRISTINE/.kendex-generated.json"
printf 'sandbox\n' >"$PRISTINE/docs/guide.md"
printf 'sandbox\n' >"$PRISTINE/AGENTS.md"
(
  cd "$PRISTINE"
  git init -q .
  git config gc.auto 0
  git config maintenance.auto false
  git config user.name "refresh tests"
  git config user.email "tests@example.invalid"
  git add -A
  git commit -q -m "sandbox"
)

SANDBOX_N=0
DIR=""
sandbox() { # sets DIR to a fresh copy of the pristine repo
  # A GLOBAL, not a printed path: `dir="$(sandbox)"` would run the counter
  # in a subshell, every case would land on the same directory, and the
  # copies would pile up inside one another.
  if [ -n "$DIR" ] && ! rm -rf -- "$DIR"; then
    printf 'sandbox-error=cleanup value=%s\n' "$DIR" >&2
    exit 1
  fi
  SANDBOX_N=$((SANDBOX_N + 1))
  DIR="$TMP/case.$SANDBOX_N"
  cp -R "$PRISTINE" "$DIR"
}

commit() { # DIR — re-commit whatever the case mutated
  (cd "$1" && git add -A && git commit -q -m "case" --allow-empty)
}

OUT=""
RC=0
# Append a setting in the consumer's committed environment table.
settings() { # DIR KEY VALUE
  printf '%s = "%s"\n' "$2" "$3" >>"$1/kendex.settings.toml"
}

cp -R "$REFRESH_DIR" "$PRISTINE/refresh"
export MSYS=winsymlinks:nativestrict
mkdir "$PRISTINE/skills"
# The release needs the parser even when the consumer installs no settings package.
cp -R "$SKILLS_DIR/github-repository-settings" "$PRISTINE/skills/"
link_release_skill() { # ROOT NAME
  ln -s "../.agents/skills/$2" "$1/skills/$2"
  [ -L "$1/skills/$2" ] ||
    { printf 'refresh-fixture: skills=not-symlink value=%s\n' "$2" >&2; exit 1; }
}
for release_skill in change-scope harness-ci review-gate; do
  link_release_skill "$PRISTINE" "$release_skill"
done
commit "$PRISTINE"
