# shellcheck shell=bash
# Consumer workflow fixtures use the shared sandbox and real API parser.
. "$TEST_DIR/lib/sandbox.sh"
. "$SKILLS_DIR/github-repository-settings/tests/lib/workflow-edit.sh"

historical_refresh_files() { # REVISION DESTINATION PATH...
  local revision="$1" destination="$2"
  shift 2
  mkdir -p "$destination"
  git -C "$REFRESH_DIR/.." archive "$revision" "$@" | tar -x -C "$destination"
}
# Shipment history is a data-only catalog. Only the transport in disposable
# adopter copies changes; production has no fixture setting or acceptance path.
# f7db7e89 shipped at the template path kendex once rendered into consumers;
# the current caller ships at its release-tree path.
CATALOG="$TMP/catalog"
mkdir -p "$CATALOG/skills/review-gate/templates"
git -C "$CATALOG" init -q -b main
git -C "$CATALOG" config gc.auto 0
git -C "$CATALOG" config maintenance.auto false
git -C "$CATALOG" config user.name fixture
git -C "$CATALOG" config user.email fixture@example.invalid
git -C "$REFRESH_DIR" show f7db7e89:skills/review-gate/templates/kendex-refresh.yml >"$TMP/shipped-historical"
cp "$TMP/shipped-historical" "$CATALOG/skills/review-gate/templates/kendex-refresh.yml"
commit "$CATALOG"

trust_refresh_transport() { # DISPOSABLE_ROOT [HISTORICAL_SCRIPT]
  python3 - "${2:-$1/refresh/adopt-refresh.sh}" "$CATALOG" <<'TRANSPORT'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve(); text = p.read_text()
old = 'https://github.com/vanillagreencom/kendex.git'
assert text.count(old) == 1, 'fixture-error=edit-matches value=' + repr(old)
changed = text.replace(old, sys.argv[2])
assert changed != text, 'fixture-error=edit-unchanged value=' + sys.argv[1]
p.write_text(changed)
TRANSPORT
}
trust_refresh_transport "$PRISTINE"

CALLER="$REFRESH_DIR/kendex-refresh.yml"
ship_caller_template() { # TEMPLATE_FILE
  mkdir -p "$CATALOG/refresh"
  cp "$1" "$CATALOG/refresh/kendex-refresh.yml"
  commit "$CATALOG"
}
ship_caller_template "$CALLER"

snapshot_adoption() {
  cp "$DIR/.kendex-generated.json" "$TMP/adoption-inventory"
  cp "$DIR/.github/workflows/kendex-refresh.yml" "$TMP/adoption-workflow"
}

adoption_preserved() { # EXACT_ERROR_RECORD
  [ "$RC" -ne 0 ] && grep -qxF -- "$1" <<<"$OUT" &&
    cmp -s "$TMP/adoption-inventory" "$DIR/.kendex-generated.json" &&
    cmp -s "$TMP/adoption-workflow" "$DIR/.github/workflows/kendex-refresh.yml" &&
    ! grep -qE '^(ok|FAIL|note) check=workflow-' <<<"$OUT"
}

# Project selection loads orch's kendex-env.sh through the release copy's link.
cp -R "$SKILLS_DIR/orch" "$PRISTINE/.agents/skills/orch"
link_release_skill "$PRISTINE" orch
BIN="$TMP/bin"
FIXTURES="$TMP/github"
mkdir -p "$BIN" "$FIXTURES"
cp "$SKILLS_DIR/github-repository-settings/tests/lib/gh-shim.sh" "$BIN/gh-shim"
chmod +x "$BIN/gh-shim"
cp "$BIN/gh-shim" "$BIN/gh"
cat >"$BIN/sleep" <<'SLEEP'
#!/usr/bin/env bash
set -euo pipefail
printf 'sleep %s\n' "$*" >>"$TEST_STATE/calls"
SLEEP
chmod +x "$BIN/sleep"
printf '{"full_name":"acme/widgets","default_branch":"main","owner":{"type":"Organization"}}\n' >"$FIXTURES/repository.json"
printf '{"environments":[{"name":"kendex","deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}]}\n' >"$FIXTURES/environments.json"
printf '{"branch_policies":[{"name":"main","type":"branch"}]}\n' >"$FIXTURES/branch-policies.json"
printf '{"secrets":[{"name":"FLEET_GH_APP_ID"},{"name":"FLEET_GH_APP_PRIVATE_KEY"}]}\n' >"$FIXTURES/environment-secrets-kendex.json"
printf '{"secrets":[]}\n' >"$FIXTURES/repository-secrets.json"
printf '{"secrets":[]}\n' >"$FIXTURES/organization-actions-secrets.json"

# run_refresh_command ROOT SCRIPT [ARGS...] keeps host credentials outside the
# child and reports through the sandbox's OUT and RC contract.
run_refresh_command() {
  local root="$1" script="$2"
  shift 2
  # The adopter gives gh an explicit production environment. The executable
  # fixture owns its own data location, rather than needing inherited inputs.
  printf '#!/usr/bin/env bash\nset -euo pipefail\nexport GH_SHIM_FIXTURES=%q GH_SHIM_FAIL=%q\nexec %q "$@"\n' \
    "$FIXTURES" "${SHIM_FAIL:-}" "$BIN/gh-shim" >"$BIN/gh"
  chmod +x "$BIN/gh"
  # The release copy's caller, which the current adopter reads by default,
  # is named so a historical adopter copied elsewhere reads the same bytes.
  if [ "${script##*/}" = adopt-refresh.sh ]; then
    case " $* " in
      *' --templates-dir '*) ;;
      *) set -- --templates-dir "$root/refresh" "$@" ;;
    esac
  fi
  RC=0
  OUT="$(cd "$root" && env -i PATH="$BIN:/usr/bin:/bin" HOME="$TMP" \
    GH_SHIM_FIXTURES="$FIXTURES" GH_SHIM_FAIL="${SHIM_FAIL:-}" \
    "$script" "$@" 2>&1)" || RC=$?
}

# The rolling refresh runner uses real git and isolates all service inputs.
# RUNNER_ARGS, an array, holds the runner's own arguments.
run_refresh() { # CONTENT VERIFY CLASS
  local result=0
  local catalog_env=()
  if [ -n "${CATALOG_REV-v1.7.0}" ]; then
    catalog_env=("KENDEX_CATALOG_REV=${CATALOG_REV-v1.7.0}")
  fi
  # LAND_TOKEN, where a row sets it, is the landing app's token.
  if [ -n "${LAND_TOKEN:-}" ]; then
    catalog_env+=("KENDEX_LAND_TOKEN=$LAND_TOKEN")
  fi
  # LAND_CONFIGURED, where a row sets it, is what the shared workflow says
  # of the landing names.
  if [ -n "${LAND_CONFIGURED:-}" ]; then
    catalog_env+=("KENDEX_LAND_CONFIGURED=$LAND_CONFIGURED")
  fi
  rm -f -- "${TMP:?}/state/auth" "$TMP/state/push-refused" "$TMP/state/refreshed" \
    "$TMP/state/head-reads" "$TMP/state/shown-head" "$TMP/state/arm-attempted" \
    "$TMP/state/armed" "$TMP/state/queued" "$TMP/state/merged" "$TMP/state/arm-state.json" \
    "$TMP/state/disarm-attempted"
  if jq -e '.data.repository.pullRequest.autoMergeRequest != null' "$TMP/state/start-state.json" >/dev/null 2>&1; then
    : >"$TMP/state/armed"
  fi
  : >"$TMP/state/summary"
  OUT="$(cd "$repo" && env -i PATH="$TMP/bin:$PATH" HOME="$TMP/home" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GH_TOKEN=test-token GITHUB_TOKEN=other-test-token GITHUB_STEP_SUMMARY="$TMP/state/summary" TEST_VERSION_EXIT="${VERSION_EXIT:-0}" TEST_SECRET=private-test-value GH_REPO=acme/test REFRESH_APP_SLUG=lanes ${catalog_env[@]+"${catalog_env[@]}"} ${PROJECT_SETTING_ENV[@]+"${PROJECT_SETTING_ENV[@]}"} TEST_STATE="$TMP/state" TEST_REAL_GIT="$REAL_GIT" TEST_CONTENT="$1" TEST_VERIFY="$2" TEST_CLASS="$3" TEST_MEASURED="${MEASURED:-true}" TEST_REASON="${CLASS_REASON:-cause=renders-match-their-sources}" TEST_CLASS_EXIT="${CLASS_EXIT:-0}" TEST_CLASS_NOTES="${CLASS_NOTES:-}" TEST_APPLY_EXIT="${APPLY_EXIT:-0}" TEST_LISTS_PRUNE="${LISTS_PRUNE:-}" TEST_LEASE_RACE="${LEASE_RACE:-}" TEST_PUSH_MODE="${PUSH_MODE:-normal}" TEST_PUSH_QUERY="${PUSH_QUERY:-pass}" TEST_START_QUERY="${START_QUERY:-pass}" TEST_DISARM_MODE="${DISARM_MODE:-pass}" TEST_HEAD_MODE="${HEAD_MODE:-matched}" TEST_ARM_MODE="${ARM_MODE:-armed}" TEST_ARM_QUERY="${ARM_QUERY:-pass}" TEST_LEASE_REMOTE="${LEASE_REMOTE:-$TMP/remote}" TEST_HOSTILE="${HOSTILE:-}" TEST_REFRESH_BOT="${REFRESH_BOT:-}" TEST_REFRESH_ADDS="${REFRESH_ADDS:-}" TEST_REFRESH_SAID="${REFRESH_SAID:-}" TEST_GH_SHIM="$TMP/standard-gh" GH_SHIM_FIXTURES="$FIXTURES" "$BASH" "$runner" ${RUNNER_ARGS[@]+"${RUNNER_ARGS[@]}"} 2>&1)" || result=$?
  RC="$result"
}

# Each row runs the release runner against a committed consumer declaration.
# The historical main runner is a must-fail control for these new assertions.
run_project_rows() {
  local saved_repo="$repo" saved_runner="$runner" base name selection expected mode matched head entry
  local projects_runner="$TMP/project-release/refresh/refresh-consumer.sh"
  mkdir -p "$TMP/project-release" "$TMP/project-main"
  cp -RL "$repo/refresh" "$repo/skills" "$TMP/project-release/"
  cp -RL "$repo/refresh" "$repo/skills" "$TMP/project-main/"
  historical_refresh_files 0d7a2704642362e6f65cb1ab8949e79b58864442 "$TMP/project-main" \
    refresh/refresh-consumer.sh refresh/refresh-report.py skills/review-gate
  cp -R "$TMP/project-release" "$TMP/project-order-control"
  python3 - "$TMP/project-order-control/refresh/refresh-consumer.sh" <<'PROJECT_ORDER_CONTROL'
from pathlib import Path
import sys
path = Path(sys.argv[1]).resolve()
source = path.read_text()
adopt = '''if [ "$1" = "$ROOT" ]; then
  "$SCRIPT_DIR/adopt-refresh.sh" --templates-dir "$templates"
fi
'''
old = adopt + 'verify_status=0\n'
assert source.count(old) == 1
changed = source.replace(old, 'kendex verify --scope project\n' + old)
assert changed != source
path.write_text(changed)
PROJECT_ORDER_CONTROL
  git clone -q --branch main "$repo" "$TMP/project-consumer"
  repo="$TMP/project-consumer"
  git -C "$repo" config user.name fixture
  git -C "$repo" config user.email fixture@example.invalid
  git -C "$repo" config gc.auto 0
  git -C "$repo" config maintenance.auto false
  git init -q --bare "$TMP/project-remote"
  git --git-dir="$TMP/project-remote" config gc.auto 0
  git --git-dir="$TMP/project-remote" config maintenance.auto false
  git -C "$repo" remote set-url origin "$TMP/project-remote"
  LEASE_REMOTE="$TMP/project-remote"
  base="$(git -C "$repo" rev-parse main)"
  mkdir -p "${repo}-outside"
  printf 'schema = 7\n' >"${repo}-outside/kendex.toml"
  for mode in release main-control adoption-order-control; do
    runner="$projects_runner"
    [ "$mode" != main-control ] || runner="$TMP/project-main/refresh/refresh-consumer.sh"
    [ "$mode" != adoption-order-control ] || runner="$TMP/project-order-control/refresh/refresh-consumer.sh"
    while IFS='|' read -r name selection expected; do
      if [ "$mode" = adoption-order-control ] && [ "$name" != nested ]; then continue; fi
      git -C "$repo" reset --hard -q
      git -C "$repo" checkout -q -B main "$base"
      git -C "$repo" clean -fdq
      printf 'schema = 7\n' >"$repo/kendex.toml"
      mkdir -p "$repo/packaging/jarvis home/.agents/skills/github-repository-settings/scripts"
      printf 'schema = 7\n' >"$repo/packaging/jarvis home/kendex.toml"
      printf 'stale\n' >"$repo/packaging/jarvis home/rendered.txt"
      printf 'stale\n' >"$repo/packaging/jarvis home/bot.md"
      cat >"$repo/packaging/jarvis home/.agents/skills/github-repository-settings/scripts/github-repository-settings" <<'PROJECT_BOT'
#!/usr/bin/env bash
set -euo pipefail
[ -z "${GH_TOKEN:-}${GITHUB_TOKEN:-}${TEST_SECRET:-}" ] || exit 51
[ ! -e .fixture-render-fail ] || exit 50
# The renderer must see the project refresh in the repository index.
git diff --exit-code -- rendered.txt
printf 'updated\n' >bot.md
PROJECT_BOT
      chmod +x "$repo/packaging/jarvis home/.agents/skills/github-repository-settings/scripts/github-repository-settings"
      # An unselected project must stay stale and cannot extend root selection.
      mkdir -p "$repo/unselected"
      printf 'schema = 7\n' >"$repo/unselected/kendex.toml"
      printf 'stale\n' >"$repo/unselected/rendered.txt"
      printf '[env]\nKENDEX_REFRESH_PROJECTS = "unselected"\nGITHUB_STANDARD_BOT_REVIEW = "on"\n' >"$repo/packaging/jarvis home/kendex.settings.toml"
      PROJECT_SETTING_ENV=()
      LAND_TOKEN='' LAND_CONFIGURED=''
      case "$name" in
        nested) : >"$repo/.fixture-adoption-required" ;;
        environment) PROJECT_SETTING_ENV=("KENDEX_REFRESH_PROJECTS=packaging/jarvis home") ;;
        absolute) selection="$repo/packaging/jarvis home" ;;
        outside) selection='../project-consumer-outside' ;;
        directory-link)
          ln -s "${repo}-outside" "$repo/linked"
          [ -L "$repo/linked" ] || exit 1 ;;
        manifest-link)
          rm "$repo/packaging/jarvis home/kendex.toml"
          ln -s "${repo}-outside/kendex.toml" "$repo/packaging/jarvis home/kendex.toml"
          [ -L "$repo/packaging/jarvis home/kendex.toml" ] || exit 1 ;;
        unread)
          rm "$repo/packaging/jarvis home/kendex.toml"
          ln -s missing "$repo/packaging/jarvis home/kendex.toml"
          [ -L "$repo/packaging/jarvis home/kendex.toml" ] || exit 1 ;;
        manifest) rm "$repo/packaging/jarvis home/kendex.toml" ;;
        apply|verify|render) : >"$repo/packaging/jarvis home/.fixture-$name-fail" ;;
        # The landing check reads every selected project's sources, so a
        # nested project's other source keeps the pull request. The project
        # renders Markdown, which changes no code, so the source check decides.
        covered|third-party|coverage-unread|revision)
          LAND_TOKEN=land-token LAND_CONFIGURED=true
          printf 'rendered.md\n' >"$repo/packaging/jarvis home/.fixture-render-writes"
          case "$name" in
            third-party) printf '{"schema":1,"subscriptions":[{"enabled":true,"repo":"owner/catalog"}]}\n' >"$repo/packaging/jarvis home/.fixture-sources" ;;
            coverage-unread) : >"$repo/packaging/jarvis home/.fixture-source-unread" ;;
            revision) printf '\n[skills.probe]\nsource = "kendex"\nrev = "topic"\n' >>"$repo/packaging/jarvis home/kendex.toml" ;;
          esac ;;
      esac
      printf '[env]\nKENDEX_REFRESH_PROJECTS = "%s"\n' "$selection" >"$repo/kendex.settings.toml"
      if [ "$name" = private ]; then
        printf 'KENDEX_ENV_FILE = ".refresh-env"\n' >>"$repo/kendex.settings.toml"
        printf 'KENDEX_REFRESH_PROJECTS="packaging/jarvis home"\n' >"$repo/.refresh-env"
      fi
      commit "$repo"
      git -C "$repo" push -q --force origin main
      git --git-dir="$LEASE_REMOTE" update-ref -d refs/heads/kendex/refresh
      : >"$TMP/state/pr"
      : >"$TMP/state/calls"
      : >"$TMP/state/project-calls"
      rm -f -- "$TMP/state/adopted"
      CATALOG_REV=main
      if [ "$name" = fallback ]; then
        printf 'Error: catalog-needs-engine min=7.9.0 engine=7.8.9\n' >"$TMP/state/catalog-main-error"
      fi
      run_refresh current pass render
      matched=no
      case "$expected" in
        updated)
          if [ "$RC" -eq 0 ] &&
              head="$(git --git-dir="$LEASE_REMOTE" rev-parse refs/heads/kendex/refresh 2>/dev/null)" &&
              [ "$(git --git-dir="$LEASE_REMOTE" show "$head:packaging/jarvis home/rendered.txt")" = current ] &&
              [ "$(git --git-dir="$LEASE_REMOTE" show "$head:packaging/jarvis home/bot.md")" = updated ] &&
              [ "$(git --git-dir="$LEASE_REMOTE" show "$head:unselected/rendered.txt")" = stale ]; then
            matched=yes
            for entry in "$repo" "$repo/packaging/jarvis home"; do
              [ "$(grep -cxF "$entry|refresh --scope project --yes --leave|main" "$TMP/state/project-calls")" -eq 1 ] || matched=no
              grep -qxF "$entry|apply --scope project --yes --leave|main" "$TMP/state/project-calls" || matched=no
              grep -qxF "$entry|verify --scope project --json|main" "$TMP/state/project-calls" || matched=no
            done
          fi ;;
        fallback)
          if [ "$RC" -eq 0 ]; then
            matched=yes
            for entry in "$repo" "$repo/packaging/jarvis home"; do
              grep -qxF "$entry|refresh --scope project --yes --leave|main" "$TMP/state/project-calls" || matched=no
              grep -qxF "$entry|refresh --scope project --yes --leave|v7.8.9" "$TMP/state/project-calls" || matched=no
            done
            grep -qF 'Project `.`:' "$TMP/state/body" || matched=no
            grep -qF 'Project `packaging/jarvis home`:' "$TMP/state/body" || matched=no
          fi ;;
        landed | refresh-land=*)
          if [ "$RC" -eq 0 ] &&
              grep -qxF "$repo/packaging/jarvis home|marketplace list --scope project --json|main" "$TMP/state/project-calls"; then
            if [ "$expected" = landed ]; then
              head="$(git --git-dir="$LEASE_REMOTE" rev-parse refs/heads/main)" &&
                ! grep -q '^refresh-land=' <<<"$OUT" &&
                grep -qxF "refresh-state=landed pr=none class=render head=$head" <<<"$OUT" && matched=yes
            elif [ "$(grep '^refresh-land=' <<<"$OUT")" = "$expected" ] &&
                grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT"; then matched=yes; fi
          fi ;;
        project-*|read)
          if [ "$RC" -ne 0 ] && grep -qxF "refresh-error=$expected value=$selection" <<<"$OUT" &&
              [ ! -s "$TMP/state/project-calls" ]; then matched=yes; fi ;;
        verify)
          if [ "$RC" -eq 49 ] &&
              ! grep -qE '^git push$|^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls"; then matched=yes; fi ;;
        *)
          if [ "$RC" -ne 0 ] && grep -qxF "refresh-error=$expected" <<<"$OUT" &&
              ! grep -qE '^git push$|^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls"; then matched=yes; fi ;;
      esac
      if [ "$mode:$matched" = release:yes ] || [ "$mode:$matched" = main-control:no ] ||
          { [ "$mode:$matched" = adoption-order-control:no ] && [ "$RC" -eq 52 ]; }; then
        ok "projects $mode: $name"
      else bad "projects $mode: $name" "$OUT"; fi
      rm -f -- "$TMP/state/catalog-main-error"
    done <<'PROJECT_ROWS'
nested|packaging/jarvis home|updated
deduplicated| . ; packaging/jarvis home; packaging/jarvis home/../jarvis home;; |updated
private|unselected|updated
environment|unselected|updated
absolute||project-path
missing|missing|project-missing
outside||project-outside
directory-link|linked|project-outside
manifest-link|packaging/jarvis home|project-outside
manifest|packaging/jarvis home|project-manifest
unread|packaging/jarvis home|read
apply|packaging/jarvis home|apply value=48
verify|packaging/jarvis home|verify
render|packaging/jarvis home|bot-instructions-render value=50
covered|packaging/jarvis home|landed
third-party|packaging/jarvis home|refresh-land=skipped value=sources-uncovered
coverage-unread|packaging/jarvis home|refresh-land=unavailable value=sources-read
revision|packaging/jarvis home|refresh-land=skipped value=sources-uncovered
fallback|packaging/jarvis home|fallback
PROJECT_ROWS
  done
  repo="$saved_repo"
  runner="$saved_runner"
  unset LEASE_REMOTE CATALOG_REV PROJECT_SETTING_ENV LAND_TOKEN LAND_CONFIGURED
  : >"$TMP/state/pr"
  : >"$TMP/state/calls"
}

# The acceptance assertion also holds ordering and no publication after refusal.
# STARTS counts the run-start and fresh pre-push lifecycle reads.
refresh_push_matches() { # EXIT REASON STARTS
  local deferred_count
  [ "$RC" -eq "$1" ] || return 1
  if [ "$1" -eq 0 ]; then
    deferred_count="$(grep -c '^refresh-state=deferred ' <<<"$OUT")" || return 1
    [ "$deferred_count" -eq 1 ] || return 1
    grep -qxF "refresh-state=deferred reason=$2" <<<"$OUT" || return 1
  else
    case "$2" in
      active | armed) grep -qxF 'refresh-error=push value=73' <<<"$OUT" || return 1 ;;
      query|output) grep -qxF "refresh-error=push-state value=$2" <<<"$OUT" || return 1 ;;
      *) return 1 ;;
    esac
    if grep -q '^refresh-state=deferred ' <<<"$OUT"; then return 1; fi
  fi
  awk -v starts="$3" '
    /^git push$/ { pushes++; pushed = 1 }
    /^api graphql / { if (pushed) queries++; else before++ }
    END { if (pushes != 1 || queries != 1 || before != starts) exit 1 }
  ' "$TMP/state/calls" || return 1
  ! grep -qE '^api --method (POST|PATCH)|^pr merge .*--auto' "$TMP/state/calls"
}

# A pull request the queue holds at run start ends the run before the
# refresh: one lifecycle read and no other GitHub write. A run that reads an
# open, unqueued pull request goes on to the refresh.
refresh_start_matches() { # EXIT REASON
  local deferred_count
  [ "$RC" -eq "$1" ] || return 1
  deferred_count="$(awk '/^refresh-state=deferred / { count++ } END { print count + 0 }' <<<"$OUT")" || return 1
  case "$2" in
    queued | merged | closed)
      [ "$deferred_count" -eq 1 ] && grep -qxF "refresh-state=deferred reason=$2" <<<"$OUT" &&
        [ ! -e "$TMP/state/refreshed" ] || return 1
      [ "$(grep -c '^api graphql ' "$TMP/state/calls")" -eq 1 ] || return 1
      ! grep -qE '^git push$|^api --method (POST|PATCH)|^pr (merge|close) ' "$TMP/state/calls" ;;
    query) grep -qxF 'refresh-error=push-state value=query' <<<"$OUT" && [ "$deferred_count" -eq 0 ] &&
      [ ! -e "$TMP/state/refreshed" ] ;;
    # An armed pull request is disarmed before the push and re-armed on the
    # pushed head after it; an active one is never disarmed.
    armed)
      head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || return 1
      [ "$deferred_count" -eq 0 ] && [ -e "$TMP/state/refreshed" ] || return 1
      awk -v arm="pr merge 1 --repo acme/test --auto --squash --match-head-commit $head" '
        $0 == "pr merge 1 --repo acme/test --disable-auto" { if (!pushed) disarmed++ }
        /^git push$/ { if (disarmed == 1) pushed++ }
        $0 == arm { if (pushed == 1) armed++ }
        END { if (disarmed != 1 || pushed != 1 || armed != 1) exit 1 }
      ' "$TMP/state/calls" ;;
    active) [ "$deferred_count" -eq 0 ] && [ -e "$TMP/state/refreshed" ] &&
      ! grep -qF -- '--disable-auto' "$TMP/state/calls" ;;
    # A disarm GitHub refuses on a pull request still armed stops the run
    # after rendering, before the push.
    disarm) grep -qxF 'refresh-error=disarm pr=1 value=armed' <<<"$OUT" && [ "$deferred_count" -eq 0 ] &&
      grep -qxF 'pr merge 1 --repo acme/test --disable-auto' "$TMP/state/calls" &&
      [ "$(grep -c '^api graphql ' "$TMP/state/calls")" -eq 3 ] &&
      [ -e "$TMP/state/refreshed" ] && ! grep -qxF 'git push' "$TMP/state/calls" ;;
    *) return 1 ;;
  esac
}

reset_default() {
  git -C "$repo" reset --hard -q
  git -C "$repo" clean -fdq
  git -C "$repo" checkout -q main
}

# Assert the runner's publication record, body data and arm together. The arm
# names the rolling head the remote holds and no disable follows it.
refresh_class_matches() { # CLASS STATE REASON METHOD [MEASURED]
  local head
  head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || return 1
  [ "$RC" -eq 0 ] &&
    grep -qxF -- "refresh-state=$2 pr=1 class=$1" <<<"$OUT" &&
    grep -qxF -- "class: class=$1 measured=${5:-true} $3" "$TMP/state/body" &&
    grep -qF -- "api --method $4 repos/acme/test/pulls" "$TMP/state/calls" &&
    grep -qxF -- "pr merge 1 --repo acme/test --auto --squash --match-head-commit $head" "$TMP/state/calls" &&
    ! grep -qF -- '--disable-auto' "$TMP/state/calls" &&
    [ -f "$TMP/state/armed" ]
}

# The actual caller and shared armer decide every mutation.
run_admission_rows() {
  local saved_runner="$runner" old_head old_epoch event_epoch name has_pr armed content lifecycle disarm expected
  local matched remote_head expected_pr summary_lines line event_actor event_reason merge_calls
  mkdir -p "$TMP/admission-release" "$TMP/admission-summary-control"
  cp -RL "$repo/refresh" "$repo/skills" "$TMP/admission-release/"
  cp -RL "$repo/refresh" "$repo/skills" "$TMP/admission-summary-control/"
  # Drops the retained-head summary's version, class and settings appends.
  python3 - "$TMP/admission-summary-control/refresh/refresh-consumer.sh" <<'UNCHANGED_SUMMARY_CONTROL'
from pathlib import Path
import sys
path = Path(sys.argv[1]).resolve()
source = path.read_text()
start = 'if [ "$state" = unchanged ] && [ -z "$verify_report" ]; then\n'
assert source.count(start) == 1
offset = source.index(start)
end = source.index('\nfi\n', offset)
block = source[offset:end]
for old, new in (('"$version_report" "$class_line" >>', '"" "" >>'),
                 ('  [ -z "$settings_report" ] || ', '  : # ')):
    assert block.count(old) == 1
    block = block.replace(old, new)
changed = source[:offset] + block + source[end:]
assert changed != source
path.write_text(changed)
UNCHANGED_SUMMARY_CONTROL
  runner="$TMP/admission-release/refresh/refresh-consumer.sh"
  printf '[]\n' >"$TMP/state/branch-rules"
  ARM_MODE=merge-refused
  run_refresh admission-original pass render
  unset ARM_MODE
  rm -f -- "$TMP/state/branch-rules"
  old_head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  old_epoch="$(git --git-dir="$TMP/remote" show -s --format=%ct "$old_head")"
  if [ "$RC" -ne 74 ] || ! grep -qxF "pr merge 1 --repo acme/test --squash --match-head-commit $old_head" "$TMP/state/calls" ||
      ! grep -qxF "refresh-error=merge pr=1 pushed=$old_head value=74" <<<"$OUT"; then
    bad 'admission fixture first publication' "$OUT"
    return 1
  fi
  while IFS='|' read -r name has_pr armed content lifecycle disarm expected; do
    reset_default
    runner="$TMP/admission-release/refresh/refresh-consumer.sh"
    [ "$name" != unchanged-summary-control ] || runner="$TMP/admission-summary-control/refresh/refresh-consumer.sh"
    git --git-dir="$TMP/remote" update-ref refs/heads/kendex/refresh "$old_head"
    if [ "$name" = first ]; then git --git-dir="$TMP/remote" update-ref -d refs/heads/kendex/refresh; fi
    : >"$TMP/state/pr"
    expected_pr=none
    if [ "$has_pr" = yes ]; then printf '1\n' >"$TMP/state/pr"; expected_pr=1; fi
    jq -cn --argjson armed "$armed" \
      '{data:{repository:{ref:{target:{oid:"abc"}},pullRequest:{state:"OPEN",isInMergeQueue:false,autoMergeRequest:(if $armed then {enabledAt:"2026-10-02T01:09:07Z"} else null end)}}}}' >"$TMP/state/start-state.json"
    cp "$TMP/state/start-state.json" "$TMP/state/prepush-state.json"
    case "$lifecycle" in
      draft) : >"$TMP/state/pr-draft" ;;
      retargeted) printf '{"baseRefName":"dev"}\n' >"$TMP/state/retained-facts.json" ;;
      removed|old-removal)
        event_epoch="$old_epoch"
        [ "$lifecycle" != old-removal ] || event_epoch=$((old_epoch - 1))
        jq -cn --argjson at "$event_epoch" \
          '{removals:{nodes:[{createdAt:($at | todateiso8601)}]}}' >"$TMP/state/retained-facts.json" ;;
      person-disarm|deleted-disarmer|system-disarm)
        event_actor='{"__typename":"User"}'
        event_reason=null
        [ "$lifecycle" != deleted-disarmer ] || event_actor=null
        [ "$lifecycle" != system-disarm ] || event_reason='"CHECK_FAILED"'
        jq -cn --argjson at "$old_epoch" --argjson actor "$event_actor" --argjson code "$event_reason" \
          '{disarms:{nodes:[{createdAt:($at | todateiso8601),reason:null,reasonCode:$code,actor:$actor}]}}' >"$TMP/state/retained-facts.json" ;;
      queued) jq '.data.repository.pullRequest.isInMergeQueue = true' "$TMP/state/start-state.json" >"$TMP/state/prepush-state.json" ;;
      merged|closed) jq --arg state "$(printf '%s' "$lifecycle" | tr '[:lower:]' '[:upper:]')" '.data.repository.pullRequest.state = $state' "$TMP/state/start-state.json" >"$TMP/state/prepush-state.json" ;;
      branch-gone) jq '.data.repository.ref = null' "$TMP/state/start-state.json" >"$TMP/state/prepush-state.json" ;;
      malformed) printf 'not-json\n' >"$TMP/state/prepush-state.json" ;;
      partial) jq 'del(.data.repository.pullRequest.isInMergeQueue)' "$TMP/state/start-state.json" >"$TMP/state/prepush-state.json" ;;
      unread) : >"$TMP/state/prepush-query-failed" ;;
    esac
    DISARM_MODE="$disarm"
    if [ "$name" = disarm-race ]; then
      jq '.data.repository.pullRequest.isInMergeQueue = true' "$TMP/state/start-state.json" >"$TMP/state/disarm-state.json"
    fi
    if [ "$expected" = direct ]; then
      printf '[]\n' >"$TMP/state/branch-rules"
      printf 'false\n' >"$TMP/state/branch-protected"
    fi
    [ "$expected" != fallback ] || ARM_MODE=clean
    : >"$TMP/state/calls"
    # A setting note gives every row a settings report to carry.
    CLASS_NOTES='setting-unset: setting=HARNESS_CI_QUEUE_PATHS'
    run_refresh "$content" pass render
    unset CLASS_NOTES ARM_MODE
    remote_head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
    summary_lines=0
    for line in 'Engine version: `kendex 7.8.9 (release-build)`.' \
      'class: class=render measured=true cause=renders-match-their-sources' \
      '- <code>setting-unset: setting=HARNESS_CI_QUEUE_PATHS</code>'; do
      ! grep -qxF -- "$line" "$TMP/state/summary" || summary_lines=$((summary_lines + 1))
    done
    matched=false
    case "$expected" in
      unchanged)
        if [ "$RC" -eq 0 ] && [ "$remote_head" = "$old_head" ] &&
            grep -qxF "refresh-state=unchanged pr=$expected_pr class=render head=$old_head published=false" <<<"$OUT" &&
            ! grep -qE '^git push|^api --method (POST|PATCH)|^pr (merge|close|ready) ' "$TMP/state/calls" &&
            [ ! -e "$TMP/state/arm-attempted" ] &&
            { { [ "$armed" = true ] && [ -e "$TMP/state/armed" ]; } ||
              { [ "$armed" = false ] && [ ! -e "$TMP/state/armed" ]; }; }; then
          matched=retained
          [ "$summary_lines" -ne 3 ] || matched=true
        fi ;;
      armed|direct|fallback)
        merge_calls=1
        [ "$expected" != fallback ] || merge_calls=2
        if [ "$RC" -eq 0 ] && [ "$remote_head" = "$old_head" ] && [ "$summary_lines" -eq 3 ] &&
            ! grep -qE '^git push|^api --method (POST|PATCH)|^pr (close|ready) |--disable-auto$' "$TMP/state/calls" &&
            [ "$(grep -c '^pr merge ' "$TMP/state/calls" || :)" -eq "$merge_calls" ]; then
          if [ "$expected" = armed ]; then
            if [ -e "$TMP/state/armed" ] &&
                grep -qxF "refresh-state=armed pr=1 class=render head=$old_head published=false" <<<"$OUT" &&
                grep -qxF "pr merge 1 --repo acme/test --auto --squash --match-head-commit $old_head" "$TMP/state/calls"; then matched=true; fi
          else
            if [ -e "$TMP/state/merged" ] &&
                grep -qxF 'refresh-state=merged pr=1 class=render' <<<"$OUT" &&
                grep -qxF "pr merge 1 --repo acme/test --squash --match-head-commit $old_head" "$TMP/state/calls" &&
                { [ "$expected" != fallback ] ||
                  grep -qxF "pr merge 1 --repo acme/test --auto --squash --match-head-commit $old_head" "$TMP/state/calls"; }; then matched=true; fi
          fi
        fi ;;
      published)
        if [ "$RC" -eq 0 ] && [ "$remote_head" != "$old_head" ] &&
            grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT" &&
            [ -e "$TMP/state/armed" ] &&
            awk -v initial="$armed" -v arm="pr merge 1 --repo acme/test --auto --squash --match-head-commit $remote_head" '
              /--disable-auto$/ { if (pushed) exit 1; disabled++ }
              /^git push$/ { if (initial == "true" && disabled != 1) exit 1; pushed++ }
              $0 == arm { if (pushed != 1) exit 1; admitted++ }
              END { if (pushed != 1 || admitted != 1 || (initial == "false" && disabled)) exit 1 }
            ' "$TMP/state/calls"; then matched=true; fi ;;
      *)
        if [ "$remote_head" = "$old_head" ] &&
            ! grep -qE '^git push|^api --method (POST|PATCH)|^pr (close|ready) |^pr merge .*--auto' "$TMP/state/calls"; then
          case "$expected" in
            query|output|disarm)
              if [ "$RC" -eq 1 ] && grep -qE "^refresh-error=($expected|push-state value=$expected)( |$)" <<<"$OUT"; then matched=true; fi ;;
            *) if [ "$RC" -eq 0 ] && grep -qxF "refresh-state=deferred reason=$expected" <<<"$OUT"; then matched=true; fi ;;
          esac
        fi ;;
    esac
    if [ "$name" = unchanged-summary-control ]; then
      # Every summary line must vanish, so each line's assertion is proved.
      if [ "$matched" = retained ] && [ "$summary_lines" -eq 0 ]; then
        ok 'control: dropped retained-head summary appends turn the unchanged assertion red'
      else bad "$name admission control" "$OUT"; fi
    elif [ "$matched" = true ]; then ok "$name publication admission"
    else bad "$name publication admission" "$OUT"; fi
    rm -f -- "${TMP:?}/state/prepush-state.json" "${TMP:?}/state/disarm-state.json" "${TMP:?}/state/prepush-query-failed" \
      "${TMP:?}/state/branch-rules" "${TMP:?}/state/branch-protected" "${TMP:?}/state/pr-draft" "${TMP:?}/state/retained-facts.json"
  done <<'ADMISSION_ROWS'
unchanged-ready|yes|false|admission-original|active|pass|armed
unchanged-armed|yes|true|admission-original|active|pass|unchanged
unchanged-direct|yes|false|admission-original|active|pass|direct
unchanged-fallback|yes|false|admission-original|active|pass|fallback
unchanged-draft|yes|false|admission-original|draft|pass|unchanged
unchanged-late-queue|yes|false|admission-original|queued|pass|unchanged
unchanged-retargeted|yes|false|admission-original|retargeted|pass|unchanged
unchanged-removed|yes|false|admission-original|removed|pass|unchanged
unchanged-old-removal|yes|false|admission-original|old-removal|pass|armed
unchanged-person-disarm|yes|false|admission-original|person-disarm|pass|unchanged
unchanged-deleted-disarmer|yes|false|admission-original|deleted-disarmer|pass|unchanged
unchanged-system-disarm|yes|false|admission-original|system-disarm|pass|armed
retained-no-pr|no|false|admission-original|active|pass|unchanged
unchanged-summary-control|yes|false|admission-original|draft|pass|unchanged
changed-armed|yes|true|admission-changed|active|pass|published
changed-active|yes|false|admission-changed|active|pass|published
first|no|false|admission-first|active|pass|published
queue-race|yes|true|admission-changed|queued|pass|queued
merge-race|yes|true|admission-changed|merged|pass|merged
close-race|yes|true|admission-changed|closed|pass|closed
branch-race|yes|false|admission-changed|branch-gone|pass|branch-gone
disarm-race|yes|true|admission-changed|active|refused|queued
disarm-refused|yes|true|admission-changed|active|refused|disarm
prepush-unread|yes|true|admission-changed|unread|pass|query
prepush-malformed|yes|true|admission-changed|malformed|pass|output
prepush-partial|yes|true|admission-changed|partial|pass|output
ADMISSION_ROWS
  unset DISARM_MODE
  reset_default
  runner="$saved_runner"
  git --git-dir="$TMP/remote" update-ref -d refs/heads/kendex/refresh
  printf '{"data":{"repository":{"ref":{"target":{"oid":"abc"}},"pullRequest":{"state":"OPEN","isInMergeQueue":false,"autoMergeRequest":null}}}}\n' >"$TMP/state/start-state.json"
  : >"$TMP/state/pr"
  : >"$TMP/state/calls"
  : >"$TMP/state/creates"
}

# The service records an actual arm, queue entry or completed merge separately
# from the command's exit code. A successful command alone is not acceptance.
refresh_arm_matches() { # EXIT OUTCOME READS
  local head old_head reads=0
  head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || return 1
  old_head="$(cat "$TMP/state/old-head")" || return 1
  if [ -f "$TMP/state/head-reads" ]; then reads="$(cat "$TMP/state/head-reads")"; fi
  [ "$RC" -eq "$1" ] && [ "$reads" -eq "$3" ] || return 1
  # Each stale read owes one pause before the next request. Matching and
  # final stale reads owe no pause. The injected command records requests.
  awk -v expected="$((reads > 0 ? reads - 1 : 0))" '
    /^pr view 1 --repo acme\/test --json headRefOid --jq .headRefOid$/ {
      if (requests && pending != 1) exit 1
      requests++; pending = 0
    }
    /^sleep / {
      if (!requests || $0 != "sleep 2" || pending) exit 1
      pauses++; pending++
    }
    END { if (pending || pauses != expected) exit 1 }
  ' "$TMP/state/calls" || return 1
  case "$2" in
    armed | queued | merged)
      grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT" &&
        grep -qxF "pr merge 1 --repo acme/test --auto --squash --match-head-commit $head" "$TMP/state/calls" &&
        [ -f "$TMP/state/$2" ] &&
        awk '/^pr merge / { merged = 1 } /^api graphql / { if (merged) confirmed++ } END { if (confirmed != 1) exit 1 }' "$TMP/state/calls" ;;
    unseen)
      grep -qxF "refresh-state=unarmed pr=1 pushed=$head head=$old_head" <<<"$OUT" &&
        grep -q '^::warning title=refresh unarmed::' <<<"$OUT" &&
        ! grep -q '^pr merge ' "$TMP/state/calls" &&
        [ ! -f "$TMP/state/armed" ] ;;
    read-failed)
      grep -qxF "pr-arm-error=head-read pr=1 pushed=$head" <<<"$OUT" &&
        ! grep -q '^pr merge ' "$TMP/state/calls" ;;
    refused)
      grep -qxF "refresh-error=arm pr=1 pushed=$head head=$head value=73" <<<"$OUT" &&
        grep -qxF "pr merge 1 --repo acme/test --auto --squash --match-head-commit $head" "$TMP/state/calls" &&
        ! grep -q '^refresh-state=' <<<"$OUT" ;;
    fallback-refused)
      grep -qxF "refresh-error=merge pr=1 pushed=$head value=$1" <<<"$OUT" &&
        grep -qxF "pr merge 1 --repo acme/test --auto --squash --match-head-commit $head" "$TMP/state/calls" &&
        ! grep -q '^refresh-state=\|^refresh-error=arm ' <<<"$OUT" ;;
    active | closed)
      grep -qxF "refresh-error=arm-state pr=1 pushed=$head value=$2" <<<"$OUT" &&
        [ ! -f "$TMP/state/armed" ] && [ ! -f "$TMP/state/queued" ] &&
        ! grep -q '^refresh-state=' <<<"$OUT" ;;
    query | output)
      grep -qxF "refresh-error=push-state value=$2" <<<"$OUT" &&
        ! grep -q '^refresh-state=' <<<"$OUT" ;;
    *) return 1 ;;
  esac
}

refresh_stopped_at_class() { # REMOTE_HEAD
  local after
  after="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || return 1
  [ "$RC" -eq 1 ] && [ "$after" = "$1" ] &&
    grep -qxF 'refresh-error=read value=class' <<<"$OUT" &&
    ! grep -qE '^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls"
}

# Settings failures stop both rolling-branch publication and merge changes.
refresh_stopped_at_settings() { # REMOTE_HEAD ERROR_RECORD
  local after
  after="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || return 1
  [ "$RC" -ne 0 ] && [ "$after" = "$1" ] &&
    grep -qxF -- "$2" <<<"$OUT" &&
    ! grep -qE '^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls"
}

# Seed the inventory shape core refresh and adoption use.
record_adoption() { # ROOT PATH TEMPLATE
  python3 - "$@" <<'PY'
import hashlib
import json
from pathlib import Path
import sys
root = Path(sys.argv[1])
path, template = sys.argv[2:]
inventory = root / ".kendex-generated.json"
entries = json.loads(inventory.read_text())
entries.append({"path": path, "template": template, "templateHash": "sha256:" + hashlib.sha256((root / path).read_bytes()).hexdigest()})
inventory.write_text(json.dumps(entries) + "\n")
PY
}

# Adoption leaves the committed inventory less only PATH's record, sorted by
# path. The committed inventory must hold another path entry and another
# record, so a row that loses either goes red.
adoption_inventory() { # ROOT PATH
  python3 - "$@" <<'PY'
import json
from pathlib import Path
import subprocess
import sys
root = Path(sys.argv[1])
path = sys.argv[2]
committed = json.loads(subprocess.check_output(["git", "-C", str(root), "show", "HEAD:.kendex-generated.json"]))
expected = sorted((e for e in committed if not (isinstance(e, dict) and e["path"] == path)),
                  key=lambda e: e if isinstance(e, str) else e["path"])
assert any(isinstance(e, str) for e in expected) and any(isinstance(e, dict) for e in expected), \
    "adoption=inventory-witness value=" + json.dumps(committed)
actual = json.loads((root / ".kendex-generated.json").read_text())
assert actual == expected, "adoption=inventory value=" + json.dumps(actual)
PY
}

# Adoption leaves the template's bytes at PATH and the inventory above.
adoption_metadata() { # ROOT PATH TEMPLATE
  cmp -s "$1/$2" "$1/$3" || { printf 'adoption=workflow-bytes value=%s\n' "$2" >&2; return 1; }
  adoption_inventory "$1" "$2"
}

# The engine's refusal is the refresh runner's schema-number interface.
real_manifest_schema() {
  local root="$TMP/schema-probe" output
  mkdir -p "$root/home" "$root/project"
  printf 'schema = 1\n' >"$root/project/kendex.toml"
  output="$(cd -- "$root/project" && env -i PATH="$PATH" HOME="$root/home" KENDEX_REAL_HOME=1 \
    GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 KENDEX_UI=plain \
    "$REAL_KENDEX" apply --plan --scope project 2>&1 || true)"
  python3 - "$output" <<'ENGINE_SCHEMA'
import re
import sys
match = re.search(r"it is a schema 1 manifest, and this kendex writes schema ([0-9]+)", sys.argv[1])
if not match:
    raise SystemExit("refresh-fixture: engine-schema=missing")
print(match[1])
ENGINE_SCHEMA
}

# Each row owns its local catalog, HOME, edit and install record.
real_refresh_fixture() { # NAME [INSTALL_MANIFEST]
  local manifest="${2:-kendex.toml}"
  sandbox
  repo="$DIR"
  real_root="$TMP/real-$1"
  mkdir -p "$real_root/home/.claude" "$real_root/git/owner/catalog/skills/probe" "$repo/.claude"
  printf '%s\n' '---' 'name: probe' 'description: fixture skill' '---' 'Upstream content.' >"$real_root/git/owner/catalog/skills/probe/SKILL.md"
  git -C "$real_root/git/owner/catalog" init -q -b main
  git -C "$real_root/git/owner/catalog" config gc.auto 0
  git -C "$real_root/git/owner/catalog" config maintenance.auto false
  git -C "$real_root/git/owner/catalog" config user.name fixture
  git -C "$real_root/git/owner/catalog" config user.email fixture@example.invalid
  git -C "$real_root/git/owner/catalog" add -A
  git -C "$real_root/git/owner/catalog" commit -qm fixture
  if [ "$manifest" = kendex-local.toml ]; then
    printf 'is_source_catalog = true\n' >"$repo/kendex.toml"
  fi
  printf 'schema = %s\n[sources.cat]\nrepo = "owner/catalog"\n[install]\nharnesses = ["claude"]\nmethod = "symlink"\n[skills.probe]\nsource = "cat"\n' "$REAL_MANIFEST_SCHEMA" >"$repo/$manifest"
  (cd -- "$repo" && env -i PATH="$PATH" HOME="$real_root/home" KENDEX_REAL_HOME=1 \
    GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
    KENDEX_GIT_BASE="file://$real_root/git" KENDEX_UI=plain "$REAL_KENDEX" refresh --scope project --yes --leave)
  git -C "$repo" branch -M main
  git -C "$repo" config gc.auto 0
  git -C "$repo" config maintenance.auto false
  git -C "$repo" config user.name fixture
  git -C "$repo" config user.email fixture@example.invalid
  cp "$TMP/stub-change-class" "$repo/.agents/skills/harness-ci/scripts/change-class"
  printf '#!/usr/bin/env bash\nset -euo pipefail\n: >"$TEST_STATE/adopted"\n' >"$repo/refresh/adopt-refresh.sh"
  printf 'Hand edit.\n' >>"$repo/.agents/skills/probe/SKILL.md"
}

publish_real_fixture() {
  commit "$repo"
  git init --bare -q "$real_root/remote"
  git --git-dir="$real_root/remote" config gc.auto 0
  git --git-dir="$real_root/remote" config maintenance.auto false
  git -C "$repo" remote add origin "$real_root/remote"
  git -C "$repo" push -q origin main
  runner="$repo/refresh/refresh-consumer.sh"
  : >"$TMP/state/pr"
  : >"$TMP/state/creates"
  : >"$TMP/state/calls"
  : >"$TMP/state/kendex"
  rm -f -- "$TMP/state/body" "$TMP/state/adopted"
}

run_real_refresh() {
  RC=0
  OUT="$(cd -- "$repo" && env -i PATH="$TMP/bin:$PATH" HOME="$real_root/home" \
    GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
    GH_TOKEN=test-token GH_REPO=acme/test REFRESH_APP_SLUG=lanes KENDEX_CATALOG_REV=v1.7.0 TEST_STATE="$TMP/state" \
    GITHUB_STEP_SUMMARY="$TMP/state/summary" \
    TEST_REAL_GIT="$REAL_GIT" TEST_REAL_KENDEX="$REAL_KENDEX" TEST_KENDEX_OUTPUT="${KENDEX_OUTPUT:-normal}" \
    TEST_LEASE_REMOTE="$real_root/remote" ${REAL_LAND_TOKEN:+"KENDEX_LAND_TOKEN=$REAL_LAND_TOKEN"} \
    TEST_GH_SHIM="$TMP/standard-gh" GH_SHIM_FIXTURES="$FIXTURES" \
    TEST_CLASS=render TEST_MEASURED=true TEST_CLASS_EXIT=0 TEST_REASON=cause=renders-match-their-sources \
    KENDEX_REAL_HOME=1 KENDEX_GIT_BASE="file://$real_root/git" KENDEX_UI=plain "$BASH" "$runner" 2>&1)" || RC=$?
}

real_refresh_preserved() { # DISTINCT_ITEM_COUNT
  real_refresh_stopped "refresh-error=render-edited value=$1" &&
    [ ! -e "$TMP/state/adopted" ] &&
    while IFS= read -r hold; do
      grep -qxF -- "- $hold" <<<"$OUT" || return 1
    done <<<"$expected_holds" &&
    while IFS= read -r edited; do
      cmp -s "$real_root/before/$edited" "$repo/$edited" || return 1
    done <<<"$expected_edits"
}

real_refresh_stopped() { # ERROR_RECORD_PREFIX
  [ "$RC" -ne 0 ] && grep -qF -- "$1" <<<"$OUT" &&
    ! grep -qF -- '--discard-edits' "$TMP/state/kendex" &&
    ! grep -qF 'verify ' "$TMP/state/kendex" &&
    [ ! -s "$TMP/state/creates" ] &&
    ! git --git-dir="$real_root/remote" show-ref --verify --quiet refs/heads/kendex/refresh
}
