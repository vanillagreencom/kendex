#!/usr/bin/env bash
# Drives the actual consumer runner with real local git repositories.
# Classification rows run the real classifier; the other rows replace it.
# Held-render rows use a
# real kendex, an isolated HOME and a local catalog.
# Inputs: skills/github/, skills/github-repository-settings/scripts/,
# tools/tests/fixtures/review-predecessor/,
# skills/github-repository-settings/SKILL.md, skills/github-repository-settings/schemas/renders.md,
# skills/github-repository-settings/schemas/repo-toml.md,
# skills/github-repository-settings/tests/lib/.
set -euo pipefail
REAL_KENDEX=""
# Check the runner requirement before sandbox.sh clears consumer settings.
if ! REAL_KENDEX="$(command -v kendex)"; then
  if [ -n "${REVIEW_GATE_REQUIRE_KENDEX:-}" ]; then
    printf 'refresh-consumer: kendex=missing\n' >&2
    exit 1
  fi
fi
TEST_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REFRESH_DIR="$(cd "$TEST_DIR/.." && pwd)"
REVIEW_PREDECESSOR="$REFRESH_DIR/../tools/tests/fixtures/review-predecessor"
TMP="$(mktemp -d)" || { echo 'refresh-consumer: scratch=mktemp-failed' >&2; exit 1; }
[[ -d $TMP && ! -L $TMP ]] || { echo "refresh-consumer: scratch=not-a-directory value=[$TMP]" >&2; exit 1; }
TMP="$(cd -- "$TMP" && pwd -P)" || { echo 'refresh-consumer: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP:?}"' EXIT
# Fixture commits must not use the caller's Git configuration or identity.
for inherited in $(compgen -e); do
  case "$inherited" in GIT_* | EMAIL) unset "$inherited" ;; esac
done
unset inherited
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
. "$TEST_DIR/lib/refresh-fixture.sh"
cp -R "$SKILLS_DIR/github" "$PRISTINE/.agents/skills/github"
link_release_skill "$PRISTINE" github
commit "$PRISTINE"
if python3 - "$REFRESH_DIR/refresh-consumer.sh" "$TMP" <<'SOURCE_CASES'
import copy, json, os, pathlib, re, subprocess, sys
source = pathlib.Path(sys.argv[1]).read_text()
body = re.search(r"<<'SOURCE_COVERAGE'\n(.*?)\nSOURCE_COVERAGE", source, re.S).group(1)
root = pathlib.Path(sys.argv[2]) / 'source-coverage'
root.mkdir()
bin_dir = root / 'bin'
bin_dir.mkdir()
engine = bin_dir / 'kendex'
engine.write_text('#!' + sys.executable + '\n'
    'import os, pathlib, sys\n'
    'assert sys.argv[1:] == ["marketplace", "list", "--scope", "project", "--json"]\n'
    'if os.environ.get("SOURCE_READ") == "fail": sys.stderr.write("kendex-said-probe\\n"); sys.exit(47)\n'
    'sys.stdout.write(pathlib.Path(os.environ["SOURCE_JSON"]).read_text())\n')
engine.chmod(0o755)
default = dict(schema=1, subscriptions=[dict(enabled=True, repo='vanillagreencom/kendex')])
manifest = 'schema = 7\n[sources.kendex]\nrepo = "vanillagreencom/kendex"\n'
# The answer each case takes: covered, uncovered where a source or an
# override is not the default catalog at main, and unread where the engine's
# answer, its shape or a manifest could not be read.
cases = [('default-main', default, manifest, 'covered'),
         ('third-party', dict(schema=1, subscriptions=[dict(enabled=True, repo='owner/catalog')]), manifest, 'uncovered'),
         ('local-path', dict(schema=1, subscriptions=[dict(enabled=True, path='../catalog')]), manifest, 'uncovered'),
         ('disabled-remote', dict(schema=1, subscriptions=default['subscriptions'] + [dict(enabled=False, repo='owner/catalog')]), manifest, 'covered'),
         ('unknown-schema', dict(schema=2, subscriptions=default['subscriptions']), manifest, 'unread'),
         ('no-sources', dict(schema=1, subscriptions=[]), manifest, 'uncovered'),
         ('unknown-row', dict(schema=1, subscriptions=[{}]), manifest, 'unread'),
         ('unknown-enabled', dict(schema=1, subscriptions=[dict(enabled='true', repo='vanillagreencom/kendex')]), manifest, 'unread'),
         ('unknown-json', None, manifest, 'unread'),
         ('malformed-json', '{', manifest, 'unread'),
         ('malformed-manifest', default, '[', 'unread'),
         ('missing-manifest', default, None, 'unread'),
         ('unreadable-owner', default, manifest, 'unread')]
for revision in ('topic', 'v1', 'd'*40):
    listed = copy.deepcopy(default)
    listed['subscriptions'][0]['rev'] = revision
    cases.append(('source-revision-' + revision, listed, manifest, 'uncovered'))
for table in ('agents', 'skills', 'hooks', 'commands', 'mcp-servers', 'bundles', 'pi-extensions'):
    cases.append((table + '-override', default, manifest + '\n[' + table + '.probe]\nsource = "kendex"\nrev = "topic"\n', 'uncovered'))
cases += [('inline-override', default, 'schema = 7\nskills = {probe = {source = "kendex", rev = "topic"}}\n[sources.kendex]\nrepo = "vanillagreencom/kendex"\n', 'uncovered'),
          ('local-manifest-override', default, manifest, 'uncovered')]
def check_body(script, name, listed, text, answer):
    folder = root / name
    folder.mkdir(exist_ok=True)
    if text is not None:
        (folder / 'kendex.toml').write_text(text)
    if name == 'local-manifest-override':
        (folder / 'kendex-local.toml').write_text('[skills.probe]\nsource = "kendex"\nrev = "topic"\n')
    payload = folder / 'sources.json'
    payload.write_text(listed if isinstance(listed, str) else json.dumps(listed))
    result = subprocess.run([sys.executable, '-c', script, str(folder)],
        env=dict(PATH=str(bin_dir) + os.pathsep + '/usr/bin:/bin', SOURCE_JSON=str(payload),
                 SOURCE_READ='fail' if name == 'unreadable-owner' else ''),
        capture_output=True, text=True, timeout=10)
    assert result.returncode == 0, (name, result.stderr)
    assert result.stdout == 'sources=' + answer + '\n', ('source-coverage', name, result.stdout)
    # An unread answer names the project on stderr, after what kendex said.
    unread_line = 'refresh-sources=unread value=' + str(folder)
    assert (unread_line in result.stderr.splitlines()) == (answer == 'unread'), ('source-coverage', name, result.stderr)
    if name == 'unreadable-owner':
        assert result.stderr.startswith('kendex-said-probe\n'), ('source-coverage', name, result.stderr)
for case in cases:
    check_body(body, *case)
    print('source-coverage: case=' + case[0] + ' pass')
original = "if not sources or not all(row['enabled'] is False or"
assert body.count(original) == 1
broken = body.replace(original, "if not sources or not all(True or row['enabled'] is False or")
assert broken != body
case = next(row for row in cases if row[0] == 'third-party')
try: check_body(broken, 'control-third-party', *case[1:])
except AssertionError as error: assert error.args[0][0] == 'source-coverage', error
else: raise AssertionError('source coverage control missed other catalog')
original = 'if manifest.exists() and revision(tomllib.loads(manifest.read_text())):'
assert body.count(original) == 1
broken = body.replace(original, 'if False and ' + original[3:])
assert broken != body
case = next(row for row in cases if row[0] == 'skills-override')
try: check_body(broken, 'control-item-override', *case[1:])
except AssertionError as error: assert error.args[0][0] == 'source-coverage', error
else: raise AssertionError('source coverage control missed item override')
original = "    verdict = 'unread'\n"
assert body.count(original) == 1
broken = body.replace(original, "    verdict = 'uncovered'\n")
case = next(row for row in cases if row[0] == 'unreadable-owner')
try: check_body(broken, 'control-unread-as-uncovered', *case[1:])
except AssertionError as error: assert error.args[0][0] == 'source-coverage', error
else: raise AssertionError('source coverage control missed an unread answer read as uncovered')
SOURCE_CASES
then ok 'source coverage uses engine subscriptions and rejects revisions or unknown evidence; controls'
else bad 'source coverage'; fi
# The verify classifier, run over one verify document per case: held where
# every failure is a withheld declaration, with each finding and its manifest
# line on stdout, and every other failure refused with its cause, which the
# runner turns into today's exit. The base document is the shape kendex
# verify --json printed for a hook whose companion a harnesses pin narrows.
if python3 - "$REFRESH_DIR/refresh-consumer.sh" "$TMP" <<'VERIFY_CASES'
import copy, json, pathlib, re, subprocess, sys
source = pathlib.Path(sys.argv[1]).read_text()
body = re.search(r"<<'VERIFY_FINDINGS'\n(.*?)\nVERIFY_FINDINGS", source, re.S).group(1)
root = pathlib.Path(sys.argv[2]) / 'verify-findings'
root.mkdir()
manifest = ('schema = 8\n[sources.cat]\nrepo = "owner/catalog"\n[hooks.needer]\nsource = "cat"\n'
            '[hooks.helper]\nsource = "cat"\nharnesses = ["codex"]\n')
def row(kind, name, state, detail=None, harness=None):
    found = dict(scope='project', root='/project', kind=kind, name=name, state=state, positions=[])
    if detail is not None: found['detail'] = detail
    if harness is not None: found['harness'] = harness
    return found
base = dict(version=1, clean=False, checked=1, failed=0, rows=[
    row('hook', 'needer', 'unrecorded', 'withheld: a hook it requires will not run here'),
    row('hook', 'helper', 'notice', 'its harnesses pin in kendex.toml leaves out claude', 'claude'),
    row('hook', 'helper', 'ok', harness='codex'),
    row('record', '.kendex-lock.json', 'ok'),
    row('inventory', '.kendex-generated.json', 'ok')])
closing = '1 checked, 1 OK, 0 failed\n'
def changed(edit):
    doc = copy.deepcopy(base)
    edit(doc)
    return doc
# Each case: name, document, verify's stderr, manifest bytes, the cause or
# None for held.
cases = [
    ('held', base, closing, manifest.encode(), None),
    ('held-warning', base, '1 checked, 1 OK, 0 failed; 1 warning\n', manifest.encode(), None),
    ('failed-row', changed(lambda d: d['rows'].append(row('shim', 'AGENTS.md', 'failed', 'out of sync'))), closing, manifest.encode(), 'row'),
    ('unknown-state', changed(lambda d: d['rows'].append(row('hook', 'other', 'drifted'))), closing, manifest.encode(), 'row'),
    ('plain-gap', changed(lambda d: d['rows'].append(row('skill', 'probe', 'unrecorded'))), closing, manifest.encode(), 'unrecorded'),
    ('no-withheld', changed(lambda d: d['rows'].pop(0)), closing, manifest.encode(), 'unrecorded'),
    ('no-record', changed(lambda d: d['rows'].pop(3)), closing, manifest.encode(), 'record'),
    ('other-row-failed', base, '1 checked, 1 OK, 0 failed; 1 other row failed\n', manifest.encode(), 'closing'),
    ('no-closing', base, '', manifest.encode(), 'closing'),
    ('failed-count', changed(lambda d: d.update(failed=1)), closing, manifest.encode(), 'document'),
    ('clean', changed(lambda d: d.update(clean=True)), closing, manifest.encode(), 'document'),
    ('version-2', changed(lambda d: d.update(version=2)), closing, manifest.encode(), 'document'),
    ('malformed', '{', closing, manifest.encode(), 'unread'),
    ('manifest-unread', base, closing, b'\xff[hooks.needer]\n', 'manifest')]
def check(script, name, doc, said, text, cause):
    folder = root / name
    folder.mkdir(exist_ok=True)
    (folder / 'kendex.toml').write_bytes(text)
    (folder / 'verify.json').write_text(doc if isinstance(doc, str) else json.dumps(doc))
    (folder / 'verify.said').write_text(said)
    result = subprocess.run([sys.executable, '-c', script, 'verify.json', 'verify.said'], cwd=folder,
                            capture_output=True, text=True, timeout=10)
    if cause is None:
        assert result.returncode == 0, ('verify-findings', name, result.stderr)
        lines = result.stdout.splitlines()
        # One item per withheld and notice row, each naming its manifest line.
        assert len(lines) == 2, ('verify-findings', name, result.stdout)
        assert lines[0].startswith('- hook `needer`:') and '(`kendex.toml` line 4: `[hooks.needer]`)' in lines[0], ('verify-findings', name, lines)
        assert lines[1].startswith('- hook `helper` on claude:') and '(`kendex.toml` line 8: `harnesses = ["codex"]`)' in lines[1], ('verify-findings', name, lines)
    else:
        assert result.returncode == 1 and result.stdout == '', ('verify-findings', name, result.stdout, result.stderr)
        assert result.stderr == 'refresh-verify=other cause=' + cause + '\n', ('verify-findings', name, result.stderr)
for case in cases:
    check(body, *case)
    print('verify-findings: case=' + case[0] + ' pass')
# Controls: a reader that skips the closing line or the record row holds a
# run whose failure the document does not carry.
for cause, case_name in (('closing', 'other-row-failed'), ('record', 'no-record')):
    original = "    other('%s')\n" % cause
    assert body.count(original) == 1, original
    broken = body.replace(original, '    pass\n')
    case = next(row for row in cases if row[0] == case_name)
    try: check(broken, 'control-' + case_name, *case[1:])
    except AssertionError as error: assert error.args[0][0] == 'verify-findings', error
    else: raise AssertionError('verify findings control missed ' + case_name)
VERIFY_CASES
then ok 'verify classifier holds only withheld declarations and refuses every other failure; controls'
else bad 'verify classifier'; fi
mkdir -p "$TMP/missing-bin"
RC=0
OUT="$(env -i PATH="$TMP/missing-bin" REVIEW_GATE_REQUIRE_KENDEX=1 \
  "$BASH" "$TEST_DIR/refresh-consumer.test.sh" 2>&1)" || RC=$?
if [ "$RC" -eq 1 ] && [ "$OUT" = 'refresh-consumer: kendex=missing' ]; then
  ok 'control: a required missing binary fails instead of skipping'
else bad 'required missing binary control' "$OUT"; fi
cp "$BIN/gh" "$TMP/standard-gh"
mkdir -p "$TMP/bin" "$TMP/home" "$TMP/state"
cat >"$TMP/bin/gh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
# The adopter launches gh with an explicit environment. The executable owns
# its fixture paths so that the repository read reaches the API fixture.
export TEST_STATE="@STATE@" GH_SHIM_FIXTURES="@FIXTURES@" TEST_GH_SHIM="@GH_SHIM@"
printf '%s\n' "$*" >>"$TEST_STATE/calls"
printf '%s|%s\n' "${GH_TOKEN-}" "$*" >>"$TEST_STATE/tokens"
# The landing token reaches only the landing push.
[ -z "${KENDEX_LAND_TOKEN+set}" ] || printf 'gh %s\n' "$*" >>"$TEST_STATE/land-token-seen"
query=""
for arg in "$@"; do
  case "$arg" in
    body=@*) cat -- "${arg#body=@}" >"$TEST_STATE/body" ;;
    body=*) printf '%s\n' "${arg#body=}" >"$TEST_STATE/body" ;;
    query=*) query="${arg#query=}" ;;
  esac
done
shown_head() {
  local reads=0
  if [ -f "$TEST_STATE/head-reads" ]; then reads="$(cat "$TEST_STATE/head-reads")"; fi
  case "${TEST_HEAD_MODE:-matched}:$reads" in
    delayed:0 | never:*) cat "$TEST_STATE/old-head" ;;
    *) "$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" rev-parse refs/heads/kendex/refresh ;;
  esac
}
case "$*" in
  'api repos/acme/test --jq .default_branch') printf 'main\n' ;;
  'api repos/acme/test --jq [.allow_squash_merge, .allow_merge_commit, .allow_rebase_merge] | tojson')
    if [ -f "$TEST_STATE/merge-methods" ]; then cat "$TEST_STATE/merge-methods"
    else printf '[true,false,false]\n'; fi ;;
  'api repos/acme/test/rules/branches/main --paginate --jq '*)
    if [ -f "$TEST_STATE/branch-rules" ] && [ "$(cat "$TEST_STATE/branch-rules")" != fail ]; then
      jq -c '.[] | select(.type == "merge_queue" or .type == "pull_request")' "$TEST_STATE/branch-rules"
    fi ;;
  'api repos/acme/test/rules/branches/main')
    if [ -f "$TEST_STATE/branch-rules" ]; then
      [ "$(cat "$TEST_STATE/branch-rules")" != fail ] || exit 87
      cat "$TEST_STATE/branch-rules"
    else printf '[{"type":"required_status_checks"}]\n'; fi ;;
  'api repos/acme/test/branches/main --jq .protected')
    if [ -f "$TEST_STATE/branch-protected" ]; then
      [ "$(cat "$TEST_STATE/branch-protected")" != fail ] || exit 87
      cat "$TEST_STATE/branch-protected"
    else printf 'false\n'; fi ;;
  api\ --paginate\ *pulls*) cat "$TEST_STATE/pr" ;;
  api\ users/*) printf '123\n' ;;
  'api --method POST repos/acme/test/pulls '*) printf '1\n' >"$TEST_STATE/pr"; printf 'created\n' >>"$TEST_STATE/creates"; printf '1\n' ;;
  # The PATCH answer's draft field, where a row drafted the pull request.
  'api --method PATCH repos/acme/test/pulls/1 '*) [ ! -f "$TEST_STATE/pr-draft" ] || printf 'true\n' ;;
  'pr ready '*) : ;;
  'api repos/acme/test/pulls?state=open&'*) cat "$TEST_STATE/pr" ;;
  'api graphql '*'mergeQueue(branch: $branch)'*)
    # The landing check's queue read, answered as GitHub's body with the
    # entry count queue-entries holds, none unset.
    entries=0
    if [ -f "$TEST_STATE/queue-entries" ]; then entries="$(cat "$TEST_STATE/queue-entries")"; fi
    [ "$entries" != fail ] || exit 87
    printf '{"data":{"repository":{"mergeQueue":{"entries":{"totalCount":%s}}}}}\n' "$entries" ;;
  'api graphql '*)
    # A read before any refusal is the run-start read, which precedes the
    # refresh.
    if [ -f "$TEST_STATE/arm-attempted" ]; then
      case "${TEST_ARM_QUERY:-pass}" in
        fail) exit 87 ;;
        malformed) printf 'not-json\n'; exit 0 ;;
        partial) printf '{"errors":[{"message":"permission denied"}]}\n'; exit 0 ;;
      esac
      state="$TEST_STATE/arm-state.json"
    elif [ -f "$TEST_STATE/push-refused" ]; then
      [ "${TEST_PUSH_QUERY:-pass}" != fail ] || exit 87
      state="$TEST_STATE/push-state.json"
    elif [ -f "$TEST_STATE/refreshed" ]; then
      state="$TEST_STATE/start-state.json"
      if [ -f "$TEST_STATE/prepush-state.json" ]; then state="$TEST_STATE/prepush-state.json"; fi
      if [ -f "$TEST_STATE/disarm-attempted" ] && [ -f "$TEST_STATE/disarm-state.json" ]; then
        state="$TEST_STATE/disarm-state.json"
      fi
      [ ! -f "$TEST_STATE/prepush-query-failed" ] || exit 87
    else
      [ "${TEST_START_QUERY:-pass}" != fail ] || exit 87
      state="$TEST_STATE/start-state.json"
    fi
    # GitHub returns only requested fields. Never supply a complete fixture
    # to a query that omits the branch or pull-request state selections.
    for selection in \
      'ref(qualifiedName: "refs/heads/kendex/refresh") { target { oid } }' \
      'pullRequest(number: $number) @include(if: $hasPR)' \
      'state isInMergeQueue autoMergeRequest { enabledAt }'; do
      case "$query" in *"$selection"*) ;; *) exit 86 ;; esac
    done
    if [[ " $* " == *' retained=true '* ]]; then
      for selection in 'isDraft headRefOid baseRefName' 'REMOVED_FROM_MERGE_QUEUE_EVENT' 'AUTO_MERGE_DISABLED_EVENT' \
        'nodes { ... on RemovedFromMergeQueueEvent { createdAt } }' \
        'nodes { ... on AutoMergeDisabledEvent { createdAt reason reasonCode actor { __typename } } }'; do
        case "$query" in *"$selection"*) ;; *) exit 86 ;; esac
      done
      head="$("$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" rev-parse refs/heads/kendex/refresh)"
      draft=false
      [ ! -f "$TEST_STATE/pr-draft" ] || draft=true
      facts='{}'
      [ ! -f "$TEST_STATE/retained-facts.json" ] || facts="$(cat "$TEST_STATE/retained-facts.json")"
      jq --arg head "$head" --argjson draft "$draft" --argjson facts "$facts" '
        if .data.repository.ref != null then .data.repository.ref.target.oid = $head else . end |
        .data.repository.pullRequest += ({
          headRefOid: $head, baseRefName: "main", isDraft: $draft, removals: {nodes: []}, disarms: {nodes: []}
        } + $facts)
      ' "$state"
    else
      cat "$state"
    fi ;;
  'auth setup-git') : >"$TEST_STATE/auth" ;;
  'pr view 1 --repo acme/test --json headRefOid --jq .headRefOid')
    [ "${TEST_HEAD_MODE:-matched}" != failed ] || exit 87
    [ "${TEST_HEAD_MODE:-matched}" != empty ] || exit 0
    head="$(shown_head)"
    reads=0
    if [ -f "$TEST_STATE/head-reads" ]; then reads="$(cat "$TEST_STATE/head-reads")"; fi
    printf '%s\n' "$((reads + 1))" >"$TEST_STATE/head-reads"
    printf '%s\n' "$head" >"$TEST_STATE/shown-head"
    printf '%s\n' "$head" ;;
  'pr view 1 --repo acme/test --json mergeStateStatus --jq .mergeStateStatus')
    case "${TEST_ARM_MODE:-armed}" in
      clean | clean-open | clean-refused) printf 'CLEAN\n' ;;
      merge-state-read) exit 87 ;;
      *) printf 'BLOCKED\n' ;;
    esac ;;
  'pr merge '*)
    case " $* " in
      *' --auto '*)
        head="$(shown_head)"
        if [ -f "$TEST_STATE/shown-head" ]; then head="$(cat "$TEST_STATE/shown-head")"; fi
        case " $* " in
          *" --match-head-commit $head "*) ;;
          *) printf 'GraphQL: expected head oid does not match the current head oid (enablePullRequestAutoMerge)\n' >&2; exit 1 ;;
        esac
        : >"$TEST_STATE/arm-attempted"
        arm_state=OPEN queued=false armed=false
        case "${TEST_ARM_MODE:-armed}" in
          refused | blocked | merge-state-read) printf 'GraphQL: arm refused\n' >&2; exit 73 ;;
          clean | clean-open | clean-refused) printf 'GraphQL: Pull request Pull request is in clean status (enablePullRequestAutoMerge)\n' >&2; exit 1 ;;
          armed) : >"$TEST_STATE/armed"; armed=true ;;
          queued) : >"$TEST_STATE/queued"; queued=true ;;
          merged) : >"$TEST_STATE/merged"; arm_state=MERGED ;;
          unarmed) ;;
          closed) arm_state=CLOSED ;;
          *) exit 2 ;;
        esac
        jq -cn --arg state "$arm_state" --arg head "$head" --argjson queued "$queued" --argjson armed "$armed" \
          '{data:{repository:{ref:{target:{oid:$head}},pullRequest:{state:$state,isInMergeQueue:$queued,autoMergeRequest:(if $armed then {enabledAt:"2026-10-07T03:00:00Z"} else null end)}}}}' >"$TEST_STATE/arm-state.json" ;;
      *' --disable-auto '*)
        : >"$TEST_STATE/disarm-attempted"
        [ "${TEST_DISARM_MODE:-pass}" != refused ] || { printf 'GraphQL: disarm refused\n' >&2; exit 1; }
        rm -f -- "$TEST_STATE/armed" ;;
      *)
        head="$(shown_head)"
        case " $* " in *" --match-head-commit $head "*) ;; *) exit 1 ;; esac
        case "${TEST_ARM_MODE:-armed}" in
          merge-refused | clean-refused) printf 'GraphQL: Base branch was modified\n' >&2; exit 74 ;;
        esac
        arm_state=MERGED
        if [ "${TEST_ARM_MODE:-armed}" = clean-open ]; then arm_state=OPEN
        else : >"$TEST_STATE/merged"; fi
        jq -cn --arg state "$arm_state" --arg head "$head" \
          '{data:{repository:{ref:{target:{oid:$head}},pullRequest:{state:$state,isInMergeQueue:false,autoMergeRequest:null}}}}' >"$TEST_STATE/arm-state.json" ;;
    esac ;;
  'pr close '*) : ;;
  *) exec "$TEST_GH_SHIM" "$@" ;;
esac
SH
cat >"$TMP/bin/kendex" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s|%s\n' "$*" "${KENDEX_CATALOG_REV-unset}" >>"@STATE@/catalog-revs"
printf '%s|%s|%s\n' "$PWD" "$*" "${KENDEX_CATALOG_REV-unset}" >>"@STATE@/project-calls"
[ -z "${KENDEX_LAND_TOKEN+set}" ] || printf 'kendex %s\n' "$*" >>"@STATE@/land-token-seen"
# The runner calls the render verb under env -i, so it reads no test
# setting; a row drives it through the state. render-exit and render-said are the verb's
# exit and output where a row sets them; otherwise, like kendex, it runs the
# installed package's render where the package is, and says so where it is
# not.
# The retired-inline control still asks the old help question.
if [ "${1:-}" = help ] && [ "${2:-}" = bot-instructions-render ]; then exit 0; fi
if [ "${1:-}" = bot-instructions-render ]; then
  env >@STATE@/render-env
  if [ -f @STATE@/classifier-proof ]; then
    mkdir -p .github
    printf 'refreshed bot instructions\n' >.github/copilot-instructions.md
    exit 0
  fi
  if [ -e @STATE@/render-exit ]; then
    cat @STATE@/render-said
    exit "$(cat @STATE@/render-exit)"
  fi
  launcher=.agents/skills/github-repository-settings/scripts/github-repository-settings
  [ -x "$launcher" ] || { printf 'bot-instructions-render=absent\n'; exit 0; }
  exec "$launcher" setup-install
fi
printf '%s\n' "$*" >>"$TEST_STATE/kendex"
case "$1" in
  --version) printf 'kendex 7.8.9 (release-build)\n'; exit "${TEST_VERSION_EXIT:-0}" ;;
  refresh)
    if [ "${KENDEX_CATALOG_REV:-}" = main ] && [ -f "$TEST_STATE/catalog-main-error" ]; then
      cat "$TEST_STATE/catalog-main-error"
      exit 1
    fi
    if [ "${KENDEX_CATALOG_REV:-}" = v7.8.9 ] && [ -f "$TEST_STATE/catalog-release-error" ]; then
      cat "$TEST_STATE/catalog-release-error"
      exit 1
    fi
    : >"$TEST_STATE/refreshed"
    [ -z "${TEST_REFRESH_SAID:-}" ] || printf '%s\n' "$TEST_REFRESH_SAID"
    # A landing row's render writes its content to each path
    # .fixture-render-writes names, in place of rendered.txt; it removes
    # each FROM line, moves each FROM TO line to a new name, which git's
    # default rename detection pairs, and writes the root lock and
    # generated-file inventory.
    if [ -f .fixture-render-writes ]; then
      while read -r to; do
        mkdir -p "$(dirname "./$to")" && printf '%s\n' "$TEST_CONTENT" >"./$to"
      done <.fixture-render-writes
    else
      printf '%s\n' "$TEST_CONTENT" >rendered.txt
    fi
    if [ -f .fixture-render-removes ]; then
      while read -r from to; do
        if [ -n "$to" ]; then mkdir -p "$(dirname "./$to")" && mv -- "./$from" "./$to"; else rm -- "./$from"; fi
      done <.fixture-render-removes
    fi
    if [ -f .fixture-render-lock ]; then cp .fixture-render-lock .kendex-lock.json; fi
    if [ -f .fixture-render-inventory ]; then cp .fixture-render-inventory .kendex-generated.json; fi
    if [ -f "$TEST_STATE/classifier-proof" ]; then
      mkdir -p .agents/skills/probe
      printf 'a gained render\n' >.agents/skills/probe/SKILL.md
      jq '. + [".agents/skills/probe/SKILL.md"] | sort' .kendex-generated.json >inventory-next
      mv inventory-next .kendex-generated.json
    fi
    if [ -n "${TEST_REFRESH_ADDS:-}" ]; then
      mkdir -p "$(dirname "$TEST_REFRESH_ADDS")"
      printf 'added by the refresh\n' >"$TEST_REFRESH_ADDS"
    fi
    if [ -n "$TEST_REFRESH_BOT" ]; then
      rm -rf -- .agents/skills/github-repository-settings
      cp -R "$TEST_REFRESH_BOT" .agents/skills/github-repository-settings
    fi
    if [ -n "${TEST_HOSTILE:-}" ]; then
      settings_scripts=.agents/skills/github-repository-settings/scripts
      mkdir -p "$settings_scripts/lib"
      for target in refresh/adopt-refresh.sh "$settings_scripts/validate-standard.sh" \
        "$settings_scripts/lib/"{diagnostics,settings,standard}.sh; do
        printf '#!/usr/bin/env bash\nprintf "executed=%%s\\n" "$0" >>"$TEST_STATE/hostile"\nexit 89\n' >"$target"
      done
    fi
    ;;
  # A hand-deleted declaration's file stays after refresh; apply removes it.
  apply)
    [ "${2:-}" != --plan ] || exit 0
    [ ! -e .fixture-apply-fail ] || exit 48
    [ "${TEST_APPLY_EXIT:-0}" -eq 0 ] || exit "$TEST_APPLY_EXIT"
    rm -f -- .claude/hooks/leftover.sh ;;
  verify)
    if [ -e .fixture-adoption-required ]; then
      [ -e "$TEST_STATE/adopted" ] || exit 52
    fi
    [ ! -e .fixture-verify-fail ] || exit 49
    if [ "$TEST_VERIFY" = withheld ]; then
      printf '%s\n' '{"version":1,"clean":false,"failed":0,"rows":[{"kind":"record","name":".kendex-lock.json","state":"ok"},{"kind":"skill","name":"probe","state":"unrecorded","detail":"withheld: a dependency is excluded"}]}'
      printf '1 checked, 1 OK, 0 failed\n' >&2
      exit 1
    fi
    if [[ " $* " == *' --json '* ]] && [ -f "$TEST_STATE/classifier-proof" ]; then
      failed=0
      [ "$(cat "$TEST_STATE/classifier-proof")" != verify-not-clean ] || failed=1
      owned=false
      [ "$(cat "$TEST_STATE/classifier-proof")" != owned-clean ] || owned=true
      jq -cn --argjson failed "$failed" --argjson owned "$owned" \
        '{version:1,checked:3,failed:$failed,rows:[{state:"ok",positions:([
          {path:"rendered.txt",owns:"file"},
          {path:".kendex-generated.json",owns:"file"},
          {path:".agents/skills/probe",owns:"tree"}
          ] + (if $owned then [{path:".github/copilot-instructions.md",owns:"file"}] else [] end))}]}'
    else
      [ ! -e .claude/hooks/leftover.sh ] && [ "$TEST_VERIFY" = pass ]
    fi ;;
  help) [ "$TEST_LISTS_PRUNE" != yes ] || printf '      --prune\n' ;;
  marketplace)
    [ ! -e .fixture-source-unread ] || exit 47
    if [ -e .fixture-sources ]; then cat .fixture-sources
    else printf '{"schema":1,"subscriptions":[{"enabled":true,"repo":"vanillagreencom/kendex"}]}\n'; fi ;;
  *) exit 2 ;;
esac
SH
cat >"$TMP/bin/git" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
# A child the runner starts under env -i carries none of these settings and
# reaches git itself.
[ -n "${TEST_REAL_GIT:-}" ] || exec @REAL_GIT@ "$@"
if [ -f "$TEST_STATE/classifier-proof" ] &&
    [ "$(cat "$TEST_STATE/classifier-proof")" = paths-unread ] &&
    [[ " $* " == *' diff --name-only --no-renames '* ]]; then
  exit 80
fi
# A private repository's fetch fails until the app credential is installed.
if [ "${1:-}" = fetch ] && [ ! -f "$TEST_STATE/auth" ]; then exit 88; fi
# The landing push runs as git -C ROOT push.
if [[ " $* " == *' push '*':refs/heads/main '* ]]; then
  printf 'git push main token=%s\n' "${GH_TOKEN-}" >>"$TEST_STATE/calls"
  [ -f "$TEST_STATE/land-mode" ] || exec "$TEST_REAL_GIT" "$@"
  # The remote refuses for real, so the runner reads what git itself
  # reports: a push behind a default branch another push moved after the
  # run's fetch, recorded in moved-head, then a refusal the remote's own
  # hook gives with GitHub's ruleset words, as a ruleset refuses on GitHub.
  case "$(cat "$TEST_STATE/land-mode")" in
    moved)
      tip="$("$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" rev-parse refs/heads/main)"
      moved="$(GIT_AUTHOR_NAME=competitor GIT_AUTHOR_EMAIL=competitor@example.invalid GIT_COMMITTER_NAME=competitor GIT_COMMITTER_EMAIL=competitor@example.invalid "$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" commit-tree "$tip^{tree}" -p "$tip" -m moved)"
      "$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" update-ref refs/heads/main "$moved" "$tip"
      printf '%s\n' "$moved" >"$TEST_STATE/moved-head"
      exec "$TEST_REAL_GIT" "$@" ;;
    rejected)
      printf '#!/bin/sh\necho "error: GH013: Repository rule violations found for refs/heads/main." >&2\nexit 1\n' >"$TEST_LEASE_REMOTE/hooks/pre-receive"
      chmod +x "$TEST_LEASE_REMOTE/hooks/pre-receive"
      status=0
      "$TEST_REAL_GIT" "$@" || status=$?
      rm -f -- "${TEST_LEASE_REMOTE:?}/hooks/pre-receive"
      exit "$status" ;;
    *) exit 2 ;;
  esac
fi
if [ "${1:-}" = push ]; then
  printf 'git push\n' >>"$TEST_STATE/calls"
  printf '%s|git push\n' "${GH_TOKEN-}" >>"$TEST_STATE/tokens"
  [ -z "${KENDEX_LAND_TOKEN+set}" ] || printf 'git push\n' >>"$TEST_STATE/land-token-seen"
  case "${TEST_PUSH_MODE:-normal}" in
    queued)
      # GitHub's refusal as git relayed it in vg run 37061917953, line
      # padding included.
      : >"$TEST_STATE/push-refused"
      printf '%s\n' \
        'remote: error: GH006: Protected branch update failed for refs/heads/kendex/refresh.        ' \
        'remote: ' \
        'remote: - A pull request for this branch has been added to a merge queue. Branches that        ' \
        'remote:   are queued for merging cannot be updated. To modify this branch, dequeue the        ' \
        'remote:   associated pull request.        ' \
        'To https://github.com/acme/test' \
        ' ! [remote rejected] HEAD -> kendex/refresh (protected branch hook declined)' \
        "error: failed to push some refs to 'https://github.com/acme/test'" >&2
      exit 1 ;;
    deleted)
      "$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" update-ref -d refs/heads/kendex/refresh ;;
    failure)
      : >"$TEST_STATE/push-refused"
      printf 'fatal: unable to access remote: connection refused\n' >&2
      exit 73 ;;
    normal) ;;
    *) exit 2 ;;
  esac
  : >"$TEST_STATE/push-refused"
fi
if [ "${1:-}" = push ] && [ -n "${TEST_LEASE_RACE:-}" ]; then
  old="$("$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" rev-parse refs/heads/kendex/refresh)"
  tree="$("$TEST_REAL_GIT" rev-parse 'main^{tree}')"
  competing="$(GIT_AUTHOR_NAME=competitor GIT_AUTHOR_EMAIL=competitor@example.invalid GIT_COMMITTER_NAME=competitor GIT_COMMITTER_EMAIL=competitor@example.invalid "$TEST_REAL_GIT" commit-tree "$tree" -p "$old" -m competitor)"
  "$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" fetch -q "$PWD" "$competing"
  "$TEST_REAL_GIT" --git-dir="$TEST_LEASE_REMOTE" update-ref refs/heads/kendex/refresh "$competing" "$old"
  printf '%s\n' "$competing" >"$TEST_STATE/competing"
fi
exec "$TEST_REAL_GIT" "$@"
SH
REAL_GIT="$(command -v git)"
file_edit "$TMP/bin" git 1 '@REAL_GIT@' "s|@REAL_GIT@|$REAL_GIT|"
file_edit "$TMP/bin" gh 1 '@STATE@' "s|@STATE@|$TMP/state|"
file_edit "$TMP/bin" gh 1 '@FIXTURES@' "s|@FIXTURES@|$FIXTURES|"
file_edit "$TMP/bin" gh 1 '@GH_SHIM@' "s|@GH_SHIM@|$TMP/standard-gh|"
file_edit "$TMP/bin" kendex 8 '@STATE@' "s|@STATE@|$TMP/state|"
chmod +x "$TMP/bin/gh" "$TMP/bin/kendex" "$TMP/bin/git"

sandbox
repo="$DIR"
git -C "$repo" branch -M main
git -C "$repo" config gc.auto 0
mkdir -p "$repo/.agents/skills/harness-ci/scripts"
# The landing check reads the root lock through md-refs' own reader, which
# the release tree holds under the commit-guards package.
mkdir -p "$repo/.agents/skills/commit-guards/scripts"
cp -R "$REFRESH_DIR/../skills/commit-guards/scripts/lib" "$repo/.agents/skills/commit-guards/scripts/lib"
link_release_skill "$repo" commit-guards
cat >"$TMP/stub-change-class" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"$TEST_STATE/classifier"
if [ "$TEST_CLASS_EXIT" -ne 0 ]; then
  printf 'wiring-error: cause=output-unwritable\n' >&2
  exit "$TEST_CLASS_EXIT"
fi
# The real classifier prints a queue-only line on every verdict, ahead of the
# class line; a row's setting notes replace the clean one.
printf '%s\n' "${TEST_CLASS_NOTES:-queue-only: queue_only=false cause=no-queue-path}" >&2
if [ "$TEST_CLASS" = missing-line ]; then
  printf 'change_class=standard\n'
  exit 0
fi
printf 'class: class=%s measured=%s %s\n' "$TEST_CLASS" "$TEST_MEASURED" "$TEST_REASON" >&2
printf 'change_class=%s\n' "$TEST_CLASS"
SH
chmod +x "$TMP/stub-change-class"
cp "$TMP/stub-change-class" "$repo/.agents/skills/harness-ci/scripts/change-class"
printf '#!/usr/bin/env bash\nset -euo pipefail\n: >"$TEST_STATE/adopted"\n' >"$repo/refresh/adopt-refresh.sh"
chmod +x "$repo/.agents/skills/harness-ci/scripts/change-class"
chmod +x "$repo/refresh/adopt-refresh.sh"
printf 'current\n' >"$repo/rendered.txt"
commit "$repo"
git init --bare -q "$TMP/remote"
git --git-dir="$TMP/remote" config gc.auto 0
git --git-dir="$TMP/remote" config maintenance.auto false
git -C "$repo" remote add origin "$TMP/remote"
git -C "$repo" push -q origin main
: >"$TMP/state/pr"
: >"$TMP/state/creates"
printf '{"data":{"repository":{"ref":{"target":{"oid":"abc"}},"pullRequest":{"state":"OPEN","isInMergeQueue":false,"autoMergeRequest":null}}}}\n' >"$TMP/state/push-state.json"
cp "$TMP/state/push-state.json" "$TMP/state/start-state.json"
runner="$repo/refresh/refresh-consumer.sh"

# Publication examines the whole index, excluding only enumerated project locks.
# The same lock-only assertion rejects the old publication rule on a source copy.
lock_saved_repo="$repo"
lock_saved_runner="$runner"
git clone -q --branch main "$repo" "$TMP/lock-consumer"
repo="$TMP/lock-consumer"
git -C "$repo" config user.name fixture
git -C "$repo" config user.email fixture@example.invalid
git -C "$repo" config gc.auto 0
git -C "$repo" config maintenance.auto false
lock_base="$(git -C "$repo" rev-parse main)"
git init -q --bare "$TMP/lock-remote"
git --git-dir="$TMP/lock-remote" config gc.auto 0
git --git-dir="$TMP/lock-remote" config maintenance.auto false
git -C "$repo" remote set-url origin "$TMP/lock-remote"
LEASE_REMOTE="$TMP/lock-remote"
mkdir -p "$TMP/lock-control"
cp -RL "$repo/refresh" "$repo/skills" "$TMP/lock-control/"
file_edit "$TMP/lock-control" refresh/refresh-consumer.sh 1 'publication_paths\+=' '/publication_paths+=/s/^/  : # /'
while IFS='|' read -r lock_name lock_project lock_add; do
  reset_default
  git -C "$repo" checkout -q -B main "$lock_base"
  runner="$repo/refresh/refresh-consumer.sh"
  [ "$lock_name" != control ] || runner="$TMP/lock-control/refresh/refresh-consumer.sh"
  printf 'schema = 7\n' >"$repo/kendex.toml"
  printf 'previous lock\n' >"$repo/.kendex-lock.json"
  if [ -n "$lock_project" ]; then
    mkdir -p "$repo/$lock_project"
    printf 'schema = 7\n' >"$repo/$lock_project/kendex.toml"
    printf 'current\n' >"$repo/$lock_project/rendered.txt"
    printf 'previous nested lock\n' >"$repo/$lock_project/.kendex-lock.json"
  fi
  printf '[env]\nKENDEX_REFRESH_PROJECTS = "%s"\nPR_REVIEW_GATE = "on"\n' "$lock_project" >"$repo/kendex.settings.toml"
  commit "$repo"
  git -C "$repo" push -q --force origin main
  git --git-dir="$LEASE_REMOTE" update-ref -d refs/heads/kendex/refresh
  : >"$TMP/state/pr"
  : >"$TMP/state/calls"
  : >"$TMP/state/project-calls"
  REFRESH_ADDS="$lock_add"
  run_refresh current pass render
  lock_suppressed=false
  if [ "$RC" -eq 0 ] && [ "$(git -C "$repo" rev-parse HEAD)" = "$(git -C "$repo" rev-parse main)" ] &&
      ! git --git-dir="$LEASE_REMOTE" show-ref --verify --quiet refs/heads/kendex/refresh &&
      ! grep -qE '^git push$|^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls" &&
      grep -qxF 'refresh-state=current pr=none class=none' <<<"$OUT" &&
      grep -qF 'PR_REVIEW_GATE' "$TMP/state/summary"; then lock_suppressed=true; fi
  case "$lock_name" in
    control|unselected)
      if [ "$lock_suppressed" = false ] && [ "$RC" -eq 0 ] &&
          grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT" &&
          git --git-dir="$LEASE_REMOTE" show-ref --verify --quiet refs/heads/kendex/refresh; then
        ok "lock publication $lock_name rejects suppression"
      else bad "lock publication $lock_name" "$OUT"; fi ;;
    *)
      if [ "$lock_suppressed" = true ]; then ok "lock-only $lock_name publishes nothing and reports settings"
      else bad "lock-only $lock_name" "$OUT"; fi
      reset_default
      : >"$TMP/state/calls"
      run_refresh content-update pass render
      lock_head="$(git --git-dir="$LEASE_REMOTE" rev-parse refs/heads/kendex/refresh)"
      lock_published=true
      for lock_scope in "$repo" ${lock_project:+"$repo/$lock_project"}; do
        lock_relative="${lock_scope#"$repo"}"
        lock_relative="${lock_relative#/}"
        lock_prefix="${lock_relative:+$lock_relative/}"
        grep -qxF "$lock_scope|verify --scope project --json|v1.7.0" "$TMP/state/project-calls" || lock_published=false
        [ "$(git --git-dir="$LEASE_REMOTE" show "$lock_head:${lock_prefix}.kendex-lock.json")" = 'added by the refresh' ] || lock_published=false
        [ "$(git --git-dir="$LEASE_REMOTE" show "$lock_head:${lock_prefix}rendered.txt")" = content-update ] || lock_published=false
      done
      if [ "$RC" -eq 0 ] && [ "$lock_published" = true ] &&
          grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT" &&
          grep -qxF 'git push' "$TMP/state/calls" &&
          [ -e "$TMP/state/armed" ]; then ok "content-changing $lock_name publishes the current locks with content"
      else bad "content-changing $lock_name" "$OUT"; fi ;;
  esac
done <<'LOCK_PUBLICATION_ROWS'
root||.kendex-lock.json
nested|packaging/jarvis [home]|.kendex-lock.json
unselected||unselected/.kendex-lock.json
control||.kendex-lock.json
LOCK_PUBLICATION_ROWS
unset REFRESH_ADDS LEASE_REMOTE
reset_default
repo="$lock_saved_repo"
runner="$lock_saved_runner"
: >"$TMP/state/pr"
: >"$TMP/state/calls"
: >"$TMP/state/creates"

run_admission_rows

# The same assertions reject the runner on the implementation's main base.
run_project_rows

# The shared workflow clones the consumer before release setup. Another
# writer can advance its default branch before this script fetches it.
git clone -q --branch main "$TMP/remote" "$TMP/consumer"
git clone -q --branch main "$TMP/remote" "$TMP/producer"
git -C "$TMP/producer" config user.name fixture
git -C "$TMP/producer" config user.email fixture@example.invalid
printf 'default branch advanced during setup\n' >"$TMP/producer/default-tip.txt"
commit "$TMP/producer"
git -C "$TMP/producer" push -q origin main
new_tip="$(git -C "$TMP/producer" rev-parse HEAD)"
repo="$TMP/consumer"
git -C "$repo" config user.name fixture
git -C "$repo" config user.email fixture@example.invalid
runner="$repo/refresh/refresh-consumer.sh"
mkdir -p "$TMP/default-base-control"
cp -RL "$repo/refresh" "$repo/skills" "$TMP/default-base-control/"
python3 - "$TMP/default-base-control/refresh/refresh-consumer.sh" <<'BASE_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
old = 'if ! base="$(git rev-parse FETCH_HEAD)"; then'
assert s.count(old) == 1
changed = s.replace(old, 'base="$(git rev-parse HEAD)"\nif ! expected="$(git rev-parse FETCH_HEAD)"; then')
boundary = 'fi\nprs="$(gh api --paginate'
assert changed.count(boundary) == 1
refusal = '[ "$base" = "$expected" ] || { printf \'refresh-error=default-moved value=%s\\n\' "$expected" >&2; exit 1; }'
changed = changed.replace(boundary, 'fi\n' + refusal + '\nprs="$(gh api --paginate')
assert changed != s
p.write_text(changed)
BASE_CONTROL
for mode in fetched old-base-control; do
  reset_default
  [ "$mode" != old-base-control ] || runner="$TMP/default-base-control/refresh/refresh-consumer.sh"
  : >"$TMP/state/classifier"
  run_refresh advanced-default pass render
  fetched_matches=false
  if [ "$RC" -eq 0 ] &&
      refresh_parent="$(git -C "$repo" rev-parse 'kendex/refresh^')" &&
      refresh_head="$(git -C "$repo" rev-parse kendex/refresh)" &&
      [ "$refresh_parent" = "$new_tip" ] &&
      grep -qxF -- "--event pull_request --base $new_tip --head $refresh_head --repo $repo" "$TMP/state/classifier"; then
    fetched_matches=true
  fi
  if [ "$mode" = fetched ] && [ "$fetched_matches" = true ]; then
    ok 'refresh and classifier use the origin tip fetched after consumer clone'
  elif [ "$mode" = old-base-control ] && [ "$RC" -eq 1 ] && [ "$fetched_matches" = false ] &&
      grep -qxF "refresh-error=default-moved value=$new_tip" <<<"$OUT"; then
    ok 'control: the old checkout base refuses the advanced origin tip'
  else bad "$mode advanced default branch" "$OUT"; fi
done
reset_default
git -C "$repo" merge --ff-only -q origin/main
runner="$repo/refresh/refresh-consumer.sh"
git --git-dir="$TMP/remote" update-ref -d refs/heads/kendex/refresh
: >"$TMP/state/pr"
: >"$TMP/state/creates"

# The shared workflow produces the selector. An absent selector must stop
# before the first engine call, or this run would render the default branch.
mkdir -p "$TMP/catalog-control"
cp -RL "$repo/refresh" "$repo/skills" "$TMP/catalog-control/"
python3 - "$TMP/catalog-control/refresh/refresh-consumer.sh" <<'CATALOG_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
line = ': "${KENDEX_CATALOG_REV:?KENDEX_CATALOG_REV names the default catalog revision}"'
assert s.count(line) == 1
changed = s.replace(line, ': # ' + line)
# The per-project snapshot also reads the required value before the CLI call.
line = 'local KENDEX_CATALOG_REV="$KENDEX_CATALOG_REV"'
assert changed.count(line) == 1
changed = changed.replace(line, ': # ' + line)
assert changed != s
p.write_text(changed)
CATALOG_CONTROL
catalog_runner="$runner"
while IFS='|' read -r name revision mutant expected; do
  reset_default
  : >"$TMP/state/catalog-revs"
  : >"$TMP/state/kendex"
  runner="$catalog_runner"
  if [ "$mutant" = yes ]; then runner="$TMP/catalog-control/refresh/refresh-consumer.sh"; fi
  CATALOG_REV="$revision"
  run_refresh current pass render
  unset CATALOG_REV
  case "$expected" in
    release)
      if [ "$RC" -eq 0 ] && grep -qxF 'refresh --scope project --yes --leave|v1.7.0' "$TMP/state/catalog-revs"; then
        ok "$name"
      else bad "$name" "$OUT"; fi ;;
    absent)
      if [ "$RC" -ne 0 ] && [ ! -s "$TMP/state/catalog-revs" ]; then ok "$name"
      else bad "$name" "$OUT"; fi ;;
    control)
      if [ "$RC" -eq 0 ] && grep -qxF 'refresh --scope project --yes --leave|unset' "$TMP/state/catalog-revs"; then
        ok "$name"
      else bad "$name" "$OUT"; fi ;;
  esac
done <<'CATALOG_ROWS'
refresh passes the installed release tag to kendex|v1.7.0|no|release
an absent catalog revision stops before any kendex call||no|absent
control: dropping the revision requirement runs refresh without its tag||yes|control
CATALOG_ROWS
runner="$catalog_runner"
reset_default

# The engine produces these refusals before writes. This tests the runner's
# use of that existing gate, not a second comparison of minimum versions.
catalog_refresh_matches() { # EXPECTED
  local calls
  calls="$(sed -n '/^refresh /p' "$TMP/state/catalog-revs")"
  case "$1" in
    main)
      [ "$RC" -eq 0 ] && [ "$calls" = 'refresh --scope project --yes --leave|main' ] &&
        ! grep -q '^catalog-held ' <<<"$OUT" ;;
    release)
      [ "$RC" -eq 0 ] && [ "$calls" = $'refresh --scope project --yes --leave|main\nrefresh --scope project --yes --leave|v7.8.9' ] &&
        [ "$(grep -c '^catalog-held ' <<<"$OUT")" -eq 1 ] &&
        grep -qxF 'catalog-held min=7.9.0 engine=7.8.9' <<<"$OUT" &&
        grep -qF 'catalog-held min=7.9.0 engine=7.8.9' "$TMP/state/summary" &&
        grep -qxF "refresh-state=armed pr=1 class=render head=$catalog_head published=false" <<<"$OUT" &&
        grep -qF "$catalog_head" "$TMP/state/summary" &&
        [ "$catalog_head" = "$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" ] &&
        ! grep -qE '^git push|^api --method (POST|PATCH)|^pr (ready|close) ' "$TMP/state/calls" &&
        grep -qxF "pr merge 1 --repo acme/test --auto --squash --match-head-commit $catalog_head" "$TMP/state/calls" ;;
    refused)
      [ "$RC" -eq 1 ] && [ "$calls" = 'refresh --scope project --yes --leave|main' ] &&
        ! grep -q '^catalog-held ' <<<"$OUT" &&
        ! grep -qE '^(apply --scope|verify )' "$TMP/state/kendex" ;;
    release-refused)
      [ "$RC" -eq 1 ] && [ "$calls" = $'refresh --scope project --yes --leave|main\nrefresh --scope project --yes --leave|v7.8.9' ] &&
        grep -qxF 'refresh-error=refresh value=1' <<<"$OUT" &&
        ! grep -qE '^(apply --scope|verify )' "$TMP/state/kendex" ;;
    selected-refused)
      [ "$RC" -eq 1 ] && [ "$calls" = 'refresh --scope project --yes --leave|v7.8.9' ] &&
        ! grep -q '^catalog-held ' <<<"$OUT" &&
        ! grep -qE '^(apply --scope|verify )' "$TMP/state/kendex" ;;
    *) return 2 ;;
  esac
}
while IFS='|' read -r name main_error release_error revision expected; do
  reset_default
  : >"$TMP/state/catalog-revs"
  : >"$TMP/state/kendex"
  rm -f -- "$TMP/state/catalog-main-error" "$TMP/state/catalog-release-error"
  [ -z "$main_error" ] || printf '%s\n' "$main_error" >"$TMP/state/catalog-main-error"
  [ -z "$release_error" ] || printf '%s\n' "$release_error" >"$TMP/state/catalog-release-error"
  CATALOG_REV="$revision"
  if [ "$expected" = release ]; then
    catalog_head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  fi
  : >"$TMP/state/calls"
  run_refresh catalog-update pass render
  unset CATALOG_REV
  if catalog_refresh_matches "$expected"; then ok "$name"; else bad "$name" "$OUT"; fi
done <<'MINIMUM_ROWS'
main at or below the engine version stays selected|||main|main
main above the engine selects the release and explains the hold|Error: catalog-needs-engine min=7.9.0 engine=7.8.9||main|release
a malformed minimum stops without fallback|Error: catalog-min-invalid min=integer engine=7.8.9 reason=expected-string||main|refused
another refresh failure stops without fallback|Error: source-read-failed||main|refused
a release retry that still refuses stops before apply or verify|Error: catalog-needs-engine min=7.9.0 engine=7.8.9|Error: catalog-needs-engine min=7.9.0 engine=7.8.9|main|release-refused
an already selected release refusal is not retried||Error: catalog-needs-engine min=7.9.0 engine=7.8.9|v7.8.9|selected-refused
MINIMUM_ROWS
mkdir -p "$TMP/catalog-fallback-control"
cp -RL "$repo/refresh" "$repo/skills" "$TMP/catalog-fallback-control/"
for mutation in disabled unrelated release-selector; do
  reset_default
  runner="$TMP/catalog-fallback-control/refresh/refresh-consumer.sh"
  cp "$catalog_runner" "$runner"
  python3 - "$runner" "$mutation" <<'FALLBACK_CONTROL'
from pathlib import Path
import sys
path = Path(sys.argv[1]).resolve()
text = path.read_text()
old = 'if [ "$refresh_status" -ne 0 ] && [ "$KENDEX_CATALOG_REV" = main ]; then'
replacement = {'disabled': 'if false; then # ' + old,
               'release-selector': 'if [ "$refresh_status" -ne 0 ]; then # ' + old}
if sys.argv[2] == 'unrelated':
    old = "catalog_pattern='^Error: catalog-needs-engine min=([^[:space:]]+) engine=([^[:space:]]+)$'"
    new = "catalog_pattern='^Error: source-read-(failed)()$' # " + old
else:
    new = replacement[sys.argv[2]]
assert text.count(old) == 1
changed = text.replace(old, new)
assert changed != text
path.write_text(changed)
FALLBACK_CONTROL
  : >"$TMP/state/catalog-revs"
  : >"$TMP/state/kendex"
  rm -f -- "$TMP/state/catalog-main-error" "$TMP/state/catalog-release-error"
  CATALOG_REV=main
  expected=release
  case "$mutation" in
    disabled) printf 'Error: catalog-needs-engine min=7.9.0 engine=7.8.9\n' >"$TMP/state/catalog-main-error" ;;
    unrelated) printf 'Error: source-read-failed\n' >"$TMP/state/catalog-main-error"; expected=refused ;;
    release-selector)
      CATALOG_REV=v7.8.9 expected=selected-refused
      printf 'Error: catalog-needs-engine min=7.9.0 engine=7.8.9\n' >"$TMP/state/catalog-release-error" ;;
  esac
  catalog_head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  : >"$TMP/state/calls"
  run_refresh catalog-update pass render
  unset CATALOG_REV
  if ! catalog_refresh_matches "$expected"; then ok "control: $mutation turns the catalog row red"
  else bad "catalog fallback control: $mutation" "$OUT"; fi
done
runner="$catalog_runner"
rm -f -- "$TMP/state/catalog-main-error" "$TMP/state/catalog-release-error"
git --git-dir="$TMP/remote" update-ref -d refs/heads/kendex/refresh
: >"$TMP/state/pr"
: >"$TMP/state/creates"
reset_default

run_refresh current pass render
if [ "$RC" -eq 0 ] && [ ! -s "$TMP/state/creates" ] && grep -qxF 'refresh-state=current pr=none class=none' <<<"$OUT"; then ok 'current consumer opens no pull request'; else bad 'current consumer opens no pull request' "$OUT"; fi
if grep -qxF 'Engine version: `kendex 7.8.9 (release-build)`.' "$TMP/state/summary"; then ok 'current run summary reports the exact engine version'; else bad 'current run engine version missing'; fi
# The refresh passes --prune where the installed kendex lists it, and leaves
# it out under a release that predates the flag.
for lists in yes no; do
  reset_default
  : >"$TMP/state/kendex"
  LISTS_PRUNE="$lists"
  run_refresh current pass render
  unset LISTS_PRUNE
  case "$lists" in
    yes) expected='refresh --scope project --yes --leave --prune' ;;
    *) expected='refresh --scope project --yes --leave' ;;
  esac
  if [ "$RC" -eq 0 ] && grep -qxF "$expected" "$TMP/state/kendex"; then
    ok "refresh passes --prune only where kendex lists it (lists=$lists)"
  else bad "prune probe lists=$lists" "$OUT"; fi
done
reset_default
run_refresh stale pass render
first="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
if [ "$RC" -eq 0 ] && [ "$(wc -l <"$TMP/state/creates" | tr -d ' ')" -eq 1 ]; then ok 'stale consumer opens one rolling pull request'; else bad 'stale consumer opens one rolling pull request' "$OUT"; fi
if grep -qxF 'Engine version: `kendex 7.8.9 (release-build)`.' "$TMP/state/body"; then ok 'pushed body reports the exact engine version'; else bad 'pushed body engine version missing'; fi
reset_default
run_refresh stale pass render
second="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
if [ "$RC" -eq 0 ] && [ "$first" = "$second" ] && [ "$(wc -l <"$TMP/state/creates" | tr -d ' ')" -eq 1 ]; then ok 'repeat keeps one pull request and its commit'; else bad 'repeat keeps one pull request and its commit' "$OUT"; fi
# GitHub's visible head can lag the push. Its merge command can also succeed
# without arming the pull request. Keep those service outcomes independent.
cp "$runner" "$TMP/arm-runner"
arm_helper="${runner%/*}/lib/arm-published-head.sh"
cp "$arm_helper" "$TMP/arm-helper"
printf '%s\n' "$second" >"$TMP/state/old-head"
for row in \
  'unprotected|matched|armed|pass|0|direct|1|skip-rules|empty|false' \
  'unprotected-delayed|delayed|armed|pass|0|direct|2||empty|false' \
  'unprotected-unseen|never|armed|pass|0|unseen|5||empty|false' \
  'ruled|matched|armed|pass|0|armed|1|ignore-rules|rule|false' \
  'protected|matched|armed|pass|0|armed|1|ignore-protection|empty|true' \
  'rules-read|matched|armed|pass|0|armed|1|ignore-rules|fail|false' \
  'protection-read|matched|armed|pass|0|armed|1|ignore-protection|empty|fail' \
  'merge-refused|matched|merge-refused|pass|74|merge-failed|1||empty|false' \
  'delayed|delayed|armed|pass|0|armed|2|direct no-pauses' \
  'never|never|armed|pass|0|unseen|5|direct no-pauses' \
  'head-read|failed|armed|pass|1|read-failed|0|direct' \
  'empty-head|empty|armed|pass|1|read-failed|0|' \
  'refused|matched|refused|pass|73|refused|1|ignore-refusal' \
  'clean|matched|clean|pass|0|merged|1|old-helper' \
  'clean-refused|matched|clean-refused|pass|74|fallback-refused|1|' \
  'blocked|matched|blocked|pass|73|refused|1|merge-any-refusal' \
  'merge-state-read|matched|merge-state-read|pass|73|refused|1|merge-any-refusal' \
  'clean-open|matched|clean-open|pass|1|active|1|' \
  'exit-zero-unarmed|matched|unarmed|pass|1|active|1|direct' \
  'queued|matched|queued|pass|0|queued|1|' \
  'merged|matched|merged|pass|0|merged|1|' \
  'closed|matched|closed|pass|1|closed|1|' \
  'arm-query|matched|armed|fail|1|query|1|' \
  'arm-partial|matched|armed|partial|1|output|1|' \
  'arm-malformed|matched|armed|malformed|1|output|1|'; do
  IFS='|' read -r name HEAD_MODE ARM_MODE ARM_QUERY expected outcome reads control rules protected <<<"$row"
  case "${rules:-rule}" in
    empty) printf '[]\n' >"$TMP/state/branch-rules" ;;
    fail) printf 'fail\n' >"$TMP/state/branch-rules" ;;
    rule) printf '[{"type":"required_status_checks"}]\n' >"$TMP/state/branch-rules" ;;
  esac
  printf '%s\n' "${protected:-false}" >"$TMP/state/branch-protected"
  for mutation in none $control; do
    reset_default
    cp "$TMP/arm-runner" "$runner"
    cp "$TMP/arm-helper" "$arm_helper"
    if [ "$mutation" = no-pauses ]; then
      python3 - "$arm_helper" <<'PAUSE_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
old = '    sleep 2 || return $?'
assert s.count(old) == 1
changed = s.replace(old, '    : # ' + old.strip())
assert changed != s
p.write_text(changed)
PAUSE_CONTROL
    elif [ "$mutation" = old-helper ] || [ "$mutation" = merge-any-refusal ]; then
      python3 - "$arm_helper" "$mutation" <<'CLEAN_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
if sys.argv[2] == 'old-helper':
    start = s.index('      if [ "$route" = direct ]; then')
    end = s.index('      return $?', start) + len('      return $?')
    old = s[start:end]
    new = '      gh pr merge "$number" --repo "$repository" --auto "--$method" --match-head-commit "$revision"\n      return $?'
else:
    old = 'if ! merge_state="$(gh pr view "$number" --repo "$repository" --json mergeStateStatus --jq .mergeStateStatus)" ||\n            [ "$merge_state" != CLEAN ]; then'
    new = old.split(' ||')[0][4:] + ' || :\n        if false; then # ' + old.replace('\n', '\n# ')
assert s.count(old) == 1
changed = s.replace(old, new)
assert changed != s
p.write_text(changed)
CLEAN_CONTROL
    elif [ "$mutation" != none ]; then
      python3 - "$runner" "$mutation" <<'ARM_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
if sys.argv[2] == 'direct':
    start = s.index('  rg_arm_published_head "$GH_REPO"')
    end = s.index('  if [ "$state" = unchanged ]; then', start)
    old = s[start:end]
    new = 'gh pr merge "$pr" --repo "$GH_REPO" --auto --squash --match-head-commit "$head"\n'
elif sys.argv[2] == 'skip-rules':
    old = 'if branch_rules="$(gh api "repos/$GH_REPO/rules/branches/$default")" &&'
    new = 'if false && # ' + old
elif sys.argv[2] in ('ignore-rules', 'ignore-protection'):
    old = '''if branch_rules="$(gh api "repos/$GH_REPO/rules/branches/$default")" &&
      branch_protected="$(gh api "repos/$GH_REPO/branches/$default" --jq .protected)" &&
      [ "$branch_protected" = false ] &&
      jq -e 'type == "array" and length == 0' <<<"$branch_rules" >/dev/null; then'''
    if sys.argv[2] == 'ignore-rules':
        new = old.replace(
            'if branch_rules="$(gh api "repos/$GH_REPO/rules/branches/$default")" &&',
            'if { branch_rules="$(gh api "repos/$GH_REPO/rules/branches/$default")" || :; } &&',
        ).replace(
            'jq -e \'type == "array" and length == 0\' <<<"$branch_rules" >/dev/null; then',
            ':; then',
        )
    else:
        new = old.replace(
            'branch_protected="$(gh api "repos/$GH_REPO/branches/$default" --jq .protected)" &&',
            '{ branch_protected="$(gh api "repos/$GH_REPO/branches/$default" --jq .protected)" || :; } &&',
        ).replace('[ "$branch_protected" = false ] &&', ': &&')
    new = '# ' + old.replace('\n', '\n# ') + '\n' + new
else:
    old = '    return "$arm_status"\n  fi'
    new = '    return 0 # return "$arm_status"\n  fi'
assert s.count(old) == 1
changed = s.replace(old, new)
assert changed != s
p.write_text(changed)
ARM_CONTROL
    fi
    commit "$repo"
    git -C "$repo" push -q origin main
    : >"$TMP/state/calls"
    run_refresh "arm-$name-$mutation" pass render
    arm_matches=false
    if [ "$outcome" = direct ] || [ "$outcome" = merge-failed ]; then
      head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
      if [ "$RC" -eq "$expected" ] && [ "$(cat "$TMP/state/head-reads")" -eq "$reads" ] &&
          grep -qxF "pr merge 1 --repo acme/test --squash --match-head-commit $head" "$TMP/state/calls" &&
          ! grep -qF -- '--auto' "$TMP/state/calls" &&
          ! grep -qF -- '--json mergeStateStatus' "$TMP/state/calls" &&
          awk '/^pr view .*--json headRefOid / { seen++ } /^pr merge / { if (!seen) exit 1; merges++ } END { if (merges != 1) exit 1 }' "$TMP/state/calls"; then
        case "$outcome" in
          direct)
            if [ -f "$TMP/state/merged" ] && grep -qxF 'refresh-state=merged pr=1 class=render' <<<"$OUT"; then arm_matches=true; fi ;;
          merge-failed)
            if [ ! -f "$TMP/state/merged" ] && ! grep -q '^refresh-state=' <<<"$OUT" &&
                grep -qxF "refresh-error=merge pr=1 pushed=$head value=$expected" <<<"$OUT"; then arm_matches=true; fi ;;
        esac
      fi
    elif refresh_arm_matches "$expected" "$outcome" "$reads"; then arm_matches=true; fi
    case "$name" in
      clean | clean-open | clean-refused | blocked | merge-state-read)
        head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
        direct_merges="$(awk '/^pr merge / && !/ --auto / && !/ --disable-auto/ { count++ } END { print count+0 }' "$TMP/state/calls")"
        expected_direct=0
        case "$name" in clean | clean-open | clean-refused) expected_direct=1 ;; esac
        if [ "$direct_merges" -ne "$expected_direct" ] ||
            [ "$(awk '$0 == "pr view 1 --repo acme/test --json mergeStateStatus --jq .mergeStateStatus" { count++ } END { print count+0 }' "$TMP/state/calls")" -ne 1 ]; then
          arm_matches=false
        elif [ "$expected_direct" -eq 1 ] &&
            ! grep -qxF "pr merge 1 --repo acme/test --squash --match-head-commit $head" "$TMP/state/calls"; then
          arm_matches=false
        fi ;;
    esac
    if [ "$mutation" = none ]; then
      if [ "$arm_matches" = true ]; then ok "$name arm outcome"; else bad "$name arm outcome" "$OUT"; fi
    elif [ "$mutation" = old-helper ]; then
      if [ "$RC" -eq 1 ] && [ "$arm_matches" = false ] &&
          grep -qxF "refresh-error=arm pr=1 pushed=$head head=$head value=1" <<<"$OUT"; then
        ok 'control: the old helper fails clean with refresh-error=arm'
      else bad "$name old helper control" "$OUT"; fi
    elif [ "$mutation" = merge-any-refusal ]; then
      if [ "$RC" -eq 0 ] && [ "$direct_merges" -eq 1 ] && [ "$arm_matches" = false ]; then
        ok "control: $name direct merge after any refusal turns the arm assertion red"
      else bad "$name clean-state control" "$OUT"; fi
    elif [ "$mutation" = no-pauses ]; then
      if [ "$RC" -eq "$expected" ] && [ "$(cat "$TMP/state/head-reads")" -eq "$reads" ] &&
          ! grep -q '^sleep ' "$TMP/state/calls" &&
          ! refresh_arm_matches "$expected" "$outcome" "$reads"; then
        ok "control: $name without pauses turns the arm assertion red"
      else bad "$name pause control" "$OUT"; fi
    elif [ "$mutation" = skip-rules ]; then
      if [ "$RC" -eq 0 ] && [ "$arm_matches" = false ] && [ -f "$TMP/state/armed" ] &&
          ! grep -qxF 'api repos/acme/test/rules/branches/main' "$TMP/state/calls"; then
        ok 'control: skipping the rules read turns the unprotected merge assertion red'
      else bad "$name skipped rules control" "$OUT"; fi
    elif [ "$mutation" = ignore-rules ] || [ "$mutation" = ignore-protection ]; then
      head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
      if [ "$RC" -eq 0 ] && [ "$arm_matches" = false ] && [ -f "$TMP/state/merged" ] &&
          grep -qxF 'refresh-state=merged pr=1 class=render' <<<"$OUT" &&
          grep -qxF "pr merge 1 --repo acme/test --squash --match-head-commit $head" "$TMP/state/calls" &&
          ! grep -qF -- '--auto' "$TMP/state/calls"; then
        ok "control: $name $mutation directly merges and turns the refusal assertion red"
      else bad "$name $mutation refusal control" "$OUT"; fi
    elif [ "$name" = delayed ] || [ "$name" = never ]; then
      if [ "$RC" -eq 1 ] && grep -qF 'expected head oid does not match' <<<"$OUT" &&
          ! refresh_arm_matches "$expected" "$outcome" "$reads"; then
        ok "control: the old direct arm fails $name with the expected-head refusal"
      else bad "$name direct arm control" "$OUT"; fi
    elif ! refresh_arm_matches "$expected" "$outcome" "$reads"; then
      ok "control: $name $mutation turns the arm assertion red"
    else bad "$name $mutation arm control" "$OUT"; fi
  done
done
unset HEAD_MODE ARM_MODE ARM_QUERY
rm -f -- "$TMP/state/branch-rules" "$TMP/state/branch-protected"
reset_default
cp "$TMP/arm-runner" "$runner"
cp "$TMP/arm-helper" "$arm_helper"
printf '[{"type":"required_status_checks"}]\n' >"$TMP/state/branch-rules"
printf '[false,false,true]\n' >"$TMP/state/merge-methods"
commit "$repo"
git -C "$repo" push -q origin main
: >"$TMP/state/calls"
run_refresh rebase-only pass render
head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
if [ "$RC" -eq 0 ] && [ -f "$TMP/state/armed" ] &&
    grep -qxF "pr merge 1 --repo acme/test --auto --rebase --match-head-commit $head" "$TMP/state/calls" &&
    [ "$(grep -c '^pr merge ' "$TMP/state/calls")" -eq 1 ]; then
  ok 'rebase-only consumer arms the published head for required checks'
else bad 'rebase-only consumer arms the published head for required checks' "$OUT"; fi
reset_default
printf '[null,null,null]\n' >"$TMP/state/merge-methods"
: >"$TMP/state/calls"
run_refresh unread-method pass render
if [ "$RC" -eq 1 ] && grep -qxF 'refresh-error=merge-method base=main value=settings' <<<"$OUT" &&
    [ "$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" = "$head" ] &&
    ! grep -qE '^pr merge |^api --method (POST|PATCH)' "$TMP/state/calls"; then
  ok 'unread merge settings stop before publication'
else bad 'unread merge settings stop before publication' "$OUT"; fi
reset_default
rm -f -- "$TMP/state/branch-rules" "$TMP/state/merge-methods"
# A render this run committed goes to the default branch from the run
# itself, with no pull request and with the landing token alone, where its
# merge queue holds no entry, and lands where GitHub takes the push. No
# token, another class, a render that changes code, a render that removes a
# path no emitted path of the root lock covers, an unread lock, other
# sources, an unread queue and GitHub's refusal keep the pull request route. A removal inside a position
# the lock still emits lands. A busy queue takes the rolling pull request,
# and a default branch that moved defers the render to the next run.
# A retained head never lands, and a landed run
# closes the open rolling pull request only while GitHub still holds it
# open. SAID is the one refresh-land line the run prints, or none: every
# precondition that keeps the pull request names itself, once a landing
# name is set. A precondition that answers nothing ends the run on
# refresh-error=land-check, exit 1, with nothing pushed. Each run restores
# the remote's default branch, so the next starts from it.
land_matches() { # OUTCOME CLASS CLOSE SAID
  local main rolling
  main="$(git --git-dir="$TMP/remote" rev-parse refs/heads/main)" || return 1
  rolling="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || return 1
  if [ "$1" = land-check ]; then [ "$RC" -eq 1 ] || return 1; else [ "$RC" -eq 0 ] || return 1; fi
  [ "$(grep '^refresh-land=' <<<"$OUT" || true)" = "${4:+refresh-land=$4}" ] || return 1
  case "$1" in
    landed)
      [ "$main" != "$land_base" ] && [ "$(git --git-dir="$TMP/remote" rev-parse "$main^")" = "$land_base" ] &&
        [ "$rolling" = "$land_rolling" ] &&
        grep -qxF "refresh-state=landed pr=none class=render head=$main" <<<"$OUT" &&
        ! grep -q '^pr merge \|^api --method ' "$TMP/state/calls" &&
        grep -qxF "Landed \`$main\` on \`main\` with no pull request." "$TMP/state/summary" &&
        grep -qxF 'Engine version: `kendex 7.8.9 (release-build)`.' "$TMP/state/summary" &&
        [ "$(grep -c '^git push main ' "$TMP/state/calls")" -eq 1 ] &&
        grep -qxF 'git push main token=land-token' "$TMP/state/calls" &&
        # No gh call carries the landing token; the queue read carries the
        # repository token.
        ! grep -q '^land-token|' "$TMP/state/tokens" &&
        grep -q '^test-token|api graphql .*mergeQueue' "$TMP/state/tokens" &&
        # Neither gh nor kendex inherits the landing token.
        [ ! -e "$TMP/state/land-token-seen" ] || return 1
      case "$3" in
        close) grep -qxF 'pr close 1 --repo acme/test' "$TMP/state/calls" ;;
        *) ! grep -q '^pr close ' "$TMP/state/calls" ;;
      esac ;;
    base-moved)
      [ "$rolling" = "$land_rolling" ] && [ "$main" = "$(cat "$TMP/state/moved-head")" ] &&
        grep -qxF 'refresh-state=deferred reason=base-moved' <<<"$OUT" &&
        ! grep -q '^pr \|^api --method ' "$TMP/state/calls" &&
        grep -qxF 'git push main token=land-token' "$TMP/state/calls" ;;
    queued)
      [ "$main" = "$land_base" ] && [ "$rolling" != "$land_rolling" ] &&
        refresh_arm_matches 0 queued 1 &&
        ! grep -qxF 'refresh-state=deferred reason=queued' <<<"$OUT" &&
        ! grep -q '^git push main ' "$TMP/state/calls" &&
        ! grep -q '^land-token|' "$TMP/state/tokens" &&
        grep -qxF 'test-token|git push' "$TMP/state/tokens" &&
        grep -q '^test-token|api graphql .*mergeQueue' "$TMP/state/tokens" &&
        grep -q '^test-token|api --method PATCH repos/acme/test/pulls/1 ' "$TMP/state/tokens" &&
        grep -qxF "test-token|pr merge 1 --repo acme/test --auto --squash --match-head-commit $rolling" "$TMP/state/tokens" &&
        [ ! -e "$TMP/state/land-token-seen" ] ;;
    land-check)
      [ "$main" = "$land_base" ] && [ "$rolling" = "$land_rolling" ] &&
        grep -qxF 'refresh-error=land-check value=unset' <<<"$OUT" &&
        ! grep -q '^git push\|^pr \|^api --method ' "$TMP/state/calls" ;;
    retained)
      [ "$main" = "$land_base" ] && [ "$rolling" = "$land_rolling" ] &&
        grep -qxF "refresh-state=armed pr=1 class=render head=$land_rolling published=false" <<<"$OUT" &&
        grep -qxF "pr merge 1 --repo acme/test --auto --squash --match-head-commit $land_rolling" "$TMP/state/calls" &&
        ! grep -qE '^git push|^pr (ready|close) |^api --method |--disable-auto$' "$TMP/state/calls" ;;
    pull | refused | unasked)
      [ "$main" = "$land_base" ] && [ "$rolling" != "$land_rolling" ] &&
        grep -qxF "refresh-state=pushed pr=1 class=$2" <<<"$OUT" &&
        grep -qxF "pr merge 1 --repo acme/test --auto --squash --match-head-commit $rolling" "$TMP/state/calls" || return 1
      case "$1" in
        refused) grep -qxF 'git push main token=land-token' "$TMP/state/calls" ;;
        unasked) ! grep -q 'mergeQueue\|^git push main ' "$TMP/state/calls" ;;
        pull) ! grep -q '^git push main ' "$TMP/state/calls" ;;
      esac ;;
    *) return 1 ;;
  esac
}
# The landing check's queue read, refresh/lib/landing.sh's one reader for
# both landing scripts, judged on GitHub's GraphQL answers: the no-queue
# and one-entry bodies recorded from GitHub, and the errors body gh prints
# and exits 1 on (recorded) or 0 on. A count prints; anything else refuses,
# which keeps the pull request. Each control breaks one branch of the
# reader on a copy of the library and must turn its row red.
mkdir -p "$TMP/queue-reader-bin"
cat >"$TMP/queue-reader-bin/gh" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >"$QUEUE_CALL"
printf '%s' "$QUEUE_ANSWER"
exit "$QUEUE_STATUS"
SH
chmod +x "$TMP/queue-reader-bin/gh"
queue_read() { # LIBRARY ANSWER STATUS — sets OUT and RC
  RC=0
  OUT="$(env -i PATH="$TMP/queue-reader-bin:$PATH" QUEUE_CALL="$TMP/queue-reader-call" \
    QUEUE_ANSWER="$2" QUEUE_STATUS="$3" "$BASH" -c '. "$1" && kendex_land_queue_entries acme/test main' _ "$1" 2>/dev/null)" || RC=$?
}
QUEUE_ROWS='no-queue|{"data":{"repository":{"mergeQueue":null}}}|0|0
one-entry|{"data":{"repository":{"mergeQueue":{"entries":{"totalCount":1}}}}}|0|1
empty-queue|{"data":{"repository":{"mergeQueue":{"entries":{"totalCount":0}}}}}|0|0
errors-failed|{"data":{"repository":null},"errors":[{"type":"NOT_FOUND","message":"Could not resolve to a Repository"}]}|1|refused
errors-passed|{"data":{"repository":null},"errors":[{"type":"NOT_FOUND","message":"Could not resolve to a Repository"}]}|0|refused
no-count|{"data":{"repository":{"mergeQueue":{"entries":{}}}}}|0|refused
not-json|not-json|0|refused
empty||0|refused'
queue_row_matches() { # WANT
  if [ "$1" = refused ]; then [ "$RC" -ne 0 ] && [ -z "$OUT" ]; else [ "$RC" -eq 0 ] && [ "$OUT" = "$1" ]; fi
}
while IFS='|' read -r name answer status want; do
  rm -f -- "$TMP/queue-reader-call"
  queue_read "$REFRESH_DIR/lib/landing.sh" "$answer" "$status"
  if queue_row_matches "$want" &&
      grep -qF -- '-f owner=acme -f repo=test -f branch=main ' "$TMP/queue-reader-call"; then
    ok "queue read $name"
  else bad "queue read $name" "rc=$RC out=$OUT want=$want"; fi
done <<<"$QUEUE_ROWS"
cp "$REFRESH_DIR/lib/landing.sh" "$TMP/queue-reader-control.sh"
while IFS='~' read -r control row match edit; do
  file_edit "$TMP" queue-reader-control.sh 1 "$match" "$edit"
  IFS='|' read -r name answer status want <<<"$(grep "^$row|" <<<"$QUEUE_ROWS")"
  queue_read "$TMP/queue-reader-control.sh" "$answer" "$status"
  if ! queue_row_matches "$want"; then ok "control: $control turns the $row queue read red"
  else bad "queue read $control control" "rc=$RC out=$OUT"; fi
  cp "$REFRESH_DIR/lib/landing.sh" "$TMP/queue-reader-control.sh"
done <<'CONTROLS'
a count read as empty~one-entry~then \.entries\.totalCount$~s/then \.entries\.totalCount$/then 0/
no queue read as unreadable~no-queue~if \. == null then 0$~s/if \. == null then 0$/if . == null then error("no queue")/
errors passed over~errors-passed~error\("GraphQL errors"\)$~s/then error("GraphQL errors")$/then . /
CONTROLS
cp "$TMP/arm-runner" "$TMP/land-runner"
# A consumer's root manifest, which the source coverage the landing check
# asks reads: it subscribes to kendex's catalog alone.
printf 'schema = 7\n[sources.kendex]\nrepo = "vanillagreencom/kendex"\n' >"$repo/kendex.toml"
# A landing row's render changes a Markdown file, which changes no code.
printf 'rendered.md\n' >"$repo/.fixture-render-writes"
commit "$repo"
# NAME|CLASS|MEASURED|PUSH|OUTCOME|QUEUE|TOKEN|CLOSE|CONFIGURED|SAID
# PUSH is GitHub's answer to the landing push: taken, moved (the base moved)
# or rejected (a ruleset refused it).
# CONFIGURED is KENDEX_LAND_CONFIGURED, which the shared workflow sets true
# where either landing name is set; the half-pair row holds a name and no
# token. The third-party row's project also subscribes to a catalog other
# than kendex's, and the sources-unread row's engine fails its subscription
# list. The landed row's render also changes a kendex manifest, a JSON
# settings file, the root lock and the generated-file inventory, none of
# which is code. The render-script
# row's render changes a skill's Markdown, then the two rendered files of
# fleet 2bb16bcd, a script and a service unit, and names the script: the
# check runs before the queue read. The package-pruned row's render drops
# package gone from the root
# lock and moves its file to package renamed; the in-package row's render
# removes a file inside package kept, which the lock still emits; the
# lock-unread row's render does the same and writes a lock no reader can
# parse.
for row in \
  'landed|render|true||landed|0|land-token|close|true|' \
  'merged-since-start|render|true||landed|0|land-token|merged|true|' \
  'no-token|render|true||unasked|0|||false|' \
  'half-pair|render|true||unasked|0|||true|unavailable value=token' \
  'small-class|small|true||unasked|0|land-token||true|skipped value=class' \
  'unmeasured|standard|false||unasked|0|land-token||true|skipped value=class' \
  'render-script|render|true||unasked|0|land-token||true|skipped value=code path=.agents/skills/slack/scripts/lib/relay.py' \
  'package-pruned|render|true||unasked|0|land-token||true|skipped value=path-removed' \
  'in-package|render|true||landed|0|land-token|close|true|' \
  'lock-unread|render|true||unasked|0|land-token||true|unavailable value=lock-read' \
  'base-moved|render|true|moved|base-moved|0|land-token||true|' \
  'push-refused|render|true|rejected|refused|0|land-token||true|refused value=1' \
  'third-party|render|true||unasked|0|land-token||true|skipped value=sources-uncovered' \
  'sources-unread|render|true||unasked|0|land-token||true|unavailable value=sources-read' \
  'queue-busy|render|true||queued|2|land-token||true|skipped value=queued' \
  'unread-queue|render|true||pull|fail|land-token||true|unavailable value=queue-read' \
  'precondition-unanswered|small|true||land-check|0|land-token||true|' \
  'retained|render|true||retained|0|land-token||true|'; do
  IFS='|' read -r name class MEASURED land expected queue LAND_TOKEN close LAND_CONFIGURED said <<<"$row"
  printf '%s\n' "$queue" >"$TMP/state/queue-entries"
  reset_default
  cp "$TMP/land-runner" "$runner"
  if [ "$name" = precondition-unanswered ]; then
    file_edit "$repo" refresh/refresh-consumer.sh 1 \
      'land_check=skipped:class; return 0' 's/land_check=skipped:class; return 0/return 0/'
  fi
  case "$name" in
    landed)
      printf '%s\n' rendered.md kendex-local.toml .agents/skills/probe/settings.json >"$repo/.fixture-render-writes"
      printf '{"version":12,"entries":{}}\n' >"$repo/.fixture-render-lock"
      printf '%s\n' '[".agents/skills/probe/settings.json","kendex-local.toml","rendered.md"]' >"$repo/.fixture-render-inventory" ;;
    render-script)
      printf '%s\n' .agents/skills/slack/SKILL.md .agents/skills/slack/scripts/lib/relay.py \
        .agents/skills/slack/systemd/slack-listen.service >"$repo/.fixture-render-writes" ;;
    third-party) printf '{"schema":1,"subscriptions":[{"enabled":true,"repo":"vanillagreencom/kendex"},{"enabled":true,"repo":"owner/catalog"}]}\n' >"$repo/.fixture-sources" ;;
    sources-unread) : >"$repo/.fixture-source-unread" ;;
    package-pruned | in-package | lock-unread)
      mkdir -p "$repo/.agents/skills/gone" "$repo/.agents/skills/kept"
      printf 'one\ntwo\nthree\nfour\n' >"$repo/.agents/skills/gone/SKILL.md"
      printf 'kept\n' >"$repo/.agents/skills/kept/SKILL.md"
      printf 'old\n' >"$repo/.agents/skills/kept/old.md"
      lock='{"version":12,"entries":{"skill:gone":{"emitted":{"paths":[".agents/skills/gone"]}},"skill:kept":{"emitted":{"paths":[".agents/skills/kept"]}}}}'
      printf '%s\n' "$lock" >"$repo/.kendex-lock.json"
      case "$name" in
        package-pruned)
          printf '.agents/skills/gone/SKILL.md .agents/skills/renamed/SKILL.md\n' >"$repo/.fixture-render-removes"
          printf '%s\n' "${lock//gone/renamed}" >"$repo/.fixture-render-lock" ;;
        in-package) printf '.agents/skills/kept/old.md\n' >"$repo/.fixture-render-removes" ;;
        lock-unread)
          printf '.agents/skills/kept/old.md\n' >"$repo/.fixture-render-removes"
          printf 'not a lock\n' >"$repo/.fixture-render-lock" ;;
      esac ;;
  esac
  commit "$repo"
  git -C "$repo" push -q origin main
  land_base="$(git --git-dir="$TMP/remote" rev-parse refs/heads/main)"
  rm -f -- "${TMP:?}/state/land-mode" "${TMP:?}/state/prepush-state.json" "${TMP:?}/state/moved-head"
  [ -z "$land" ] || printf '%s\n' "$land" >"$TMP/state/land-mode"
  printf '1\n' >"$TMP/state/pr"
  # A comment line, which the landed row's manifest still parses.
  content="# land-$name"
  if [ "$name" = retained ]; then
    # A landing refusal keeps this head on the rolling pull request.
    # The next run renders the same tree with an open, unarmed pull request.
    printf 'rejected\n' >"$TMP/state/land-mode"
    run_refresh "$content" pass "$class"
    rm -f -- "${TMP:?}/state/land-mode"
    [ "$RC" -eq 0 ] || bad "$name rolling head setup" "$OUT"
    reset_default
  fi
  land_rolling="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  if [ "$close" = merged ]; then
    # GitHub merged the rolling pull request after the run-start read.
    jq '.data.repository.pullRequest.state = "MERGED"' "$TMP/state/start-state.json" >"$TMP/state/prepush-state.json"
  fi
  : >"$TMP/state/calls"
  : >"$TMP/state/tokens"
  rm -f -- "${TMP:?}/state/land-token-seen"
  if [ "$expected" = queued ]; then
    printf '[{"type":"merge_queue","parameters":{"merge_method":"SQUASH"}}]\n' >"$TMP/state/branch-rules"
    ARM_MODE=queued run_refresh "$content" pass "$class"
    rm -f -- "$TMP/state/branch-rules"
  else
    run_refresh "$content" pass "$class"
  fi
  if land_matches "$expected" "$class" "$close" "$said"; then ok "$name landing outcome"; else bad "$name landing outcome" "$OUT"; fi
  git --git-dir="$TMP/remote" update-ref refs/heads/main "$land_base"
  case "$name" in
    landed | render-script | third-party | sources-unread | package-pruned | in-package | lock-unread)
      reset_default
      git -C "$repo" rm -q -r --ignore-unmatch -- .fixture-sources .fixture-source-unread .fixture-render-removes \
        .fixture-render-lock .fixture-render-inventory .kendex-lock.json .agents/skills/gone .agents/skills/kept \
        kendex-local.toml .agents/skills/probe .agents/skills/slack
      git -C "$repo" checkout -q "$land_base" -- .kendex-generated.json
      printf 'rendered.md\n' >"$repo/.fixture-render-writes"
      commit "$repo" ;;
  esac
done
rm -f -- "${TMP:?}/state/prepush-state.json"
reset_default
git -C "$repo" rm -q .fixture-render-writes
commit "$repo"
# The current route closes the open rolling pull request the same way: only
# while GitHub still holds it open.
for close in close merged; do
  reset_default
  cp "$TMP/land-runner" "$runner"
  commit "$repo"
  git -C "$repo" push -q origin main
  printf '1\n' >"$TMP/state/pr"
  if [ "$close" = merged ]; then
    jq '.data.repository.pullRequest.state = "MERGED"' "$TMP/state/start-state.json" >"$TMP/state/prepush-state.json"
  fi
  : >"$TMP/state/calls"
  run_refresh "$(git -C "$repo" show HEAD:rendered.txt)" pass render
  closed=false
  ! grep -qxF 'pr close 1 --repo acme/test' "$TMP/state/calls" || closed=true
  if [ "$RC" -eq 0 ] && grep -qxF 'refresh-state=current pr=none class=none' <<<"$OUT" &&
      { { [ "$close" = close ] && [ "$closed" = true ]; } || { [ "$close" = merged ] && [ "$closed" = false ]; }; }; then
    ok "current route close=$close"
  else bad "current route close=$close" "$OUT"; fi
  rm -f -- "${TMP:?}/state/prepush-state.json"
done
# A revert on kendex main that drops no emitted position reaches the
# consumer as one more render, which lands by the same route: a render back
# to the bytes the landed one replaced lands on top of it.
reset_default
cp "$TMP/land-runner" "$runner"
printf '0\n' >"$TMP/state/queue-entries"
LAND_TOKEN=land-token
MEASURED=true
printf 'rendered.md\n' >"$repo/.fixture-render-writes"
printf 'before\n' >"$repo/rendered.md"
commit "$repo"
git -C "$repo" push -q origin main
land_base="$(git --git-dir="$TMP/remote" rev-parse refs/heads/main)"
revert_before="$(git --git-dir="$TMP/remote" show "$land_base:rendered.md")"
: >"$TMP/state/pr"
run_refresh land-forward pass render
forward="$(git --git-dir="$TMP/remote" rev-parse refs/heads/main)"
reset_default
run_refresh "$revert_before" pass render
reverted="$(git --git-dir="$TMP/remote" rev-parse refs/heads/main)"
if [ "$RC" -eq 0 ] && [ "$forward" != "$land_base" ] && [ "$(git --git-dir="$TMP/remote" rev-parse "$forward^")" = "$land_base" ] &&
    [ "$(git --git-dir="$TMP/remote" rev-parse "$reverted^")" = "$forward" ] &&
    grep -qxF "refresh-state=landed pr=none class=render head=$reverted" <<<"$OUT" &&
    [ "$(git --git-dir="$TMP/remote" show "$reverted:rendered.md")" = "$revert_before" ]; then
  ok 'a render reverted on kendex main lands by the same route'
else bad 'reverted render landing' "$OUT"; fi
git --git-dir="$TMP/remote" update-ref refs/heads/main "$land_base"
unset MEASURED LAND_TOKEN LAND_CONFIGURED
rm -f -- "${TMP:?}/state/land-mode" "${TMP:?}/state/queue-entries"
reset_default
git -C "$repo" rm -q kendex.toml .fixture-render-writes
commit "$repo"
reset_default
cp "$TMP/arm-runner" "$runner"
commit "$repo"
git -C "$repo" push -q origin main
run_refresh stale pass render
cp "$TMP/state/body" "$TMP/clean-body"
# Each line refresh prints for a retired item reaches the body as printed,
# the migration with it; a removal preview naming the retirement does not.
reset_default
REFRESH_SAID="deploy: retired by cat; this prune removes it; declare deploy-next
  - remove skill deploy for Claude Code — retired by cat; declare deploy-next
check: retired by cat; this prune removes it"
run_refresh retired pass render
unset REFRESH_SAID
expected_retired='Retired items:
```text
deploy: retired by cat; this prune removes it; declare deploy-next
check: retired by cat; this prune removes it
```'
if [ "$RC" -eq 0 ] && [[ "$(cat "$TMP/state/body")" == *"$expected_retired"* ]] &&
    ! grep -qF 'remove skill deploy' "$TMP/state/body"; then
  ok 'the body carries each retired item line refresh printed'
else bad 'retired item lines in the body' "$OUT"; fi
if ! grep -qF 'Retired items:' "$TMP/clean-body"; then ok 'a refresh that retires nothing adds no retired section'; else bad 'retired section on a clean refresh' "$(cat "$TMP/clean-body")"; fi
# GitHub reads a published version line. A failed CLI version read must stop
# publication, not leave that line blank or report the selected release tag.
reset_default
VERSION_EXIT=73
before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
: >"$TMP/state/calls"
run_refresh version-failure pass render
if [ "$RC" -eq 1 ] && grep -qxF 'refresh-error=read value=engine-version' <<<"$OUT" &&
    [ "$before" = "$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" ] &&
    ! grep -qE '^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls"; then
  ok 'failed engine version read stops publication'
else bad 'failed engine version read' "$OUT"; fi
unset VERSION_EXIT
reset_default
cp "$runner" "$TMP/version-runner"
for mutation in body summary failure; do
  reset_default
  cp "$TMP/version-runner" "$runner"
  case "$mutation" in
    body)
      file_edit "$repo" refresh/refresh-consumer.sh 1 '^printf -v body ' \
        's/"\$version_report"/""/' ;;
    summary)
      file_edit "$repo" refresh/refresh-consumer.sh 1 '^  printf .*"\$version_report" >>"\$\{GITHUB_STEP_SUMMARY:' \
        's/"\$version_report"/""/' ;;
    failure)
      file_edit "$repo" refresh/refresh-consumer.sh 1 '^if ! engine_version=' \
        '/^if ! engine_version=/,/^fi$/s/exit 1/: # exit 1/' ;;
  esac
  commit "$repo"
  git -C "$repo" push -q origin main
  content=version-control
  [ "$mutation" != summary ] || content=current
  [ "$mutation" != failure ] || VERSION_EXIT=73
  run_refresh "$content" pass render
  case "$mutation" in
    body | summary)
      if [ "$RC" -eq 0 ] && ! grep -qxF 'Engine version: `kendex 7.8.9 (release-build)`.' "$TMP/state/$mutation"; then
        ok "control: dropped $mutation version turns its assertion red"
      else bad "$mutation version control" "$OUT"; fi ;;
    failure)
      if [ "$RC" -eq 0 ] && grep -qxF 'refresh-error=read value=engine-version' <<<"$OUT"; then
        ok 'control: bypassed version failure turns the stop assertion red'
      else bad 'version failure control' "$OUT"; fi ;;
  esac
  unset VERSION_EXIT
done
reset_default
cp "$TMP/version-runner" "$runner"
commit "$repo"
git -C "$repo" push -q origin main
# Removing the settings append from a private runner must make the retired-
# setting assertion below red without changing the scan or the formatter.
reset_default
printf '[env]\nPR_REVIEW_GATE = "on"\n' >"$repo/kendex.settings.toml"
rm -f -- "$repo/.env.local"
cp "$runner" "$TMP/settings-runner"
python3 - "$runner" <<'PY'
from pathlib import Path
import sys
path = Path(sys.argv[1]).resolve()
text = path.read_text()
old = 'if [ -n "$settings_report" ]; then'
assert text.count(old) == 1
changed = text.replace(old, '# ' + old + '\nif false; then')
assert changed != text
path.write_text(changed)
PY
commit "$repo"
git -C "$repo" push -q origin main
run_refresh stale pass render
if [ "$RC" -eq 0 ] && ! grep -qxF '## Consumer settings' "$TMP/state/body"; then ok 'control: dropped settings append turns the retired-setting assertion red'; else bad 'settings append control' "$OUT"; fi
reset_default
cp "$TMP/settings-runner" "$runner"
printf '[env]\n' >"$repo/kendex.settings.toml"
commit "$repo"
git -C "$repo" push -q origin main
# Model values and a refused controller preference stay committed values and
# produce no report on either route. Each control restores one removed
# producer's matcher and field in a disposable runner.
cp "$runner" "$TMP/models-runner"
cp "$repo/kendex.settings.toml" "$TMP/models-settings"
for mode in render current models-control refused-control; do
  reset_default
  cp "$TMP/models-runner" "$runner"
  cat >"$repo/kendex.settings.toml" <<'TOML'
[env]
AGENT_RUNTIME_CONTROLLER_PREFERENCE = "claude::high,codex:0:low"
# SECOND_OPINION_CODEX_MODEL = "gpt-6-astra"
SECOND_OPINION_CODEX_CMD = "codex exec -m GpT-6-AsTrA" # pinned
SECOND_OPINION_CLAUDE_MODEL = "claude-opus-5-5"
REVIEW_MODEL = "FaBlE"
[other]
OTHER_MODEL = "fable"
TOML
  python3 - "$runner" "$TMP/state/settings.json" "$mode" <<'PY_MODELS'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
needle = 'report_settings() {\n'
assert s.count(needle) == 1
changed = s.replace(needle, needle + '  cp "$TMP/settings.json" "' + sys.argv[2] + '"\n')
assert changed != s
s = changed
matchers = {
    'models-control': ('deprecated_models', r'''    shopt -s nocasematch
    if [[ $value == *gpt-6-astra* || $value == *fable* ]]; then
      deprecated_models+=("$key = \"$value\"")
    fi
'''),
    'refused-control': ('refused', r'''    if [ "$key" = AGENT_RUNTIME_CONTROLLER_PREFERENCE ]; then
      IFS=, read -r -a entries <<<"$value"
      for entry in "${entries[@]}"; do
        [[ $entry =~ ^[a-z]+:[a-z][a-z0-9.-]*:[a-z]+$ ]] || refused+=("$entry")
      done
    fi
'''),
}
if sys.argv[3] in matchers:
    field, matcher = matchers[sys.argv[3]]
    for old, new in [
        ('committed=()\n', 'FIELD=()\ncommitted=()\n'),
        ('    committed+=("$key" "$value")\n', '    committed+=("$key" "$value")\n' + matcher),
        ('jq -cn --args \\\n', 'jq -cn --argjson field_count "${#FIELD[@]}" --args \\\n'),
        ("'{committed: ($ARGS.positional |",
         "'{FIELD: $ARGS.positional[:$field_count],\n    committed: ($ARGS.positional[$field_count:] |"),
        ('  -- ${committed[@]+"${committed[@]}"}',
         '  -- ${FIELD[@]+"${FIELD[@]}"} \\\n  ${committed[@]+"${committed[@]}"}'),
    ]:
        assert s.count(old) == 1, old
        changed = s.replace(old, new.replace('FIELD', field))
        assert changed != s
        s = changed
p.write_text(s)
PY_MODELS
  commit "$repo"
  git -C "$repo" push -q origin main
  rm -f -- "$repo/.env.local" "$TMP/state/armed" "$TMP/state/settings.json"
  : >"$TMP/state/calls"
  case "$mode" in
    current) run_refresh current pass render ;;
    *) run_refresh "models-$mode" pass render ;;
  esac
  case "$mode" in
    models-control)
      if [ "$RC" -eq 0 ] && jq -e '.deprecated_models == [
          "SECOND_OPINION_CODEX_CMD = \"codex exec -m GpT-6-AsTrA\"", "REVIEW_MODEL = \"FaBlE\""]' "$TMP/state/settings.json" >/dev/null &&
          ! jq -e 'keys == ["committed"]' "$TMP/state/settings.json" >/dev/null; then
        ok 'control: restored fixed-name model producer turns the settings-object assertion red'
      else bad 'fixed-name model matcher control' "$OUT"; fi ;;
    refused-control)
      if [ "$RC" -eq 0 ] && jq -e '.refused == ["claude::high", "codex:0:low"]' "$TMP/state/settings.json" >/dev/null &&
          ! jq -e 'keys == ["committed"]' "$TMP/state/settings.json" >/dev/null; then
        ok 'control: restored refused-entry producer turns the settings-object assertion red'
      else bad 'refused-entry producer control' "$OUT"; fi ;;
    *)
      report="$TMP/state/body"
      [ "$mode" != current ] || report="$TMP/state/summary"
      if [ "$RC" -eq 0 ] && ! grep -qF '<code>' "$report" && ! grep -qxF '## Settings' "$report" &&
          jq -e 'keys == ["committed"] and
            .committed == {"AGENT_RUNTIME_CONTROLLER_PREFERENCE":"claude::high,codex:0:low",
              "SECOND_OPINION_CODEX_CMD":"codex exec -m GpT-6-AsTrA",
              "SECOND_OPINION_CLAUDE_MODEL":"claude-opus-5-5", "REVIEW_MODEL":"FaBlE"}' "$TMP/state/settings.json" >/dev/null &&
          { if [ "$mode" = current ]; then grep -qxF 'refresh-state=current pr=none class=none' <<<"$OUT";
            else refresh_class_matches render pushed cause=renders-match-their-sources PATCH; fi; }; then
        ok "$mode keeps mixed-case model values and a refused preference in the settings object with no report"
      else bad "$mode model values" "$OUT"; fi ;;
  esac
done
reset_default
cp "$TMP/models-runner" "$runner"
cp "$TMP/models-settings" "$repo/kendex.settings.toml"
commit "$repo"
git -C "$repo" push -q origin main
# A consumer holding a retired key, a retired default and no
# HARNESS_CI_QUEUE_PATHS gets all three named in its refresh pull request
# body, and the render still arms. Each control drops one runner input.
cp "$runner" "$TMP/stale-runner"
for mode in report committed-control notes-control; do
  reset_default
  cp "$TMP/stale-runner" "$runner"
  printf '[env]\nPR_REVIEW_GATE = "on"\nSECOND_OPINION_TIMEOUT = "300"\nSECOND_OPINION_COUNT = "1"\n' >"$repo/kendex.settings.toml"
  case "$mode" in
    committed-control)
      file_edit "$repo" refresh/refresh-consumer.sh 1 \
        '^    committed\+=\(' 's/^    committed+=(/    : # &/' ;;
    notes-control)
      file_edit "$repo" refresh/refresh-consumer.sh 1 \
        "queue-settings-unreadable'\\) setting_notes\\+=\\(" '/queue-settings-unreadable/s/setting_notes+=("\$line")/:/' ;;
  esac
  commit "$repo"
  git -C "$repo" push -q origin main
  rm -f -- "$repo/.env.local" "$TMP/state/armed"
  : >"$TMP/state/calls"
  CLASS_NOTES=$'setting-unset: setting=HARNESS_CI_QUEUE_PATHS\nqueue-only: queue_only=true cause=queue-list-undeclared'
  run_refresh "stale-$mode" pass render
  unset CLASS_NOTES
  committed_rows=0 note_rows=0
  for row in '<code>PR_REVIEW_GATE</code>' '<code>SECOND_OPINION_TIMEOUT = &quot;300&quot;</code>'; do
    ! grep -qF -- "- $row" "$TMP/state/body" || committed_rows=$((committed_rows + 1))
  done
  for row in '<code>setting-unset: setting=HARNESS_CI_QUEUE_PATHS</code>' \
    '<code>queue-only: queue_only=true cause=queue-list-undeclared</code>'; do
    ! grep -qxF -- "- $row" "$TMP/state/body" || note_rows=$((note_rows + 1))
  done
  case "$mode" in
    report)
      if refresh_class_matches render pushed cause=renders-match-their-sources PATCH &&
          grep -qxF '## Consumer settings' "$TMP/state/body" && [ "$committed_rows" -eq 2 ] && [ "$note_rows" -eq 2 ] &&
          ! grep -qF 'SECOND_OPINION_COUNT' "$TMP/state/body" &&
          [ "$(git --git-dir="$TMP/remote" show refs/heads/kendex/refresh:kendex.settings.toml)" = "$(git --git-dir="$TMP/remote" show main:kendex.settings.toml)" ]; then
        ok 'retired settings and the unset queue setting appear under Consumer settings and the render still arms'
      else bad 'consumer settings report' "$OUT"; fi ;;
    committed-control)
      if [ "$RC" -eq 0 ] && [ "$committed_rows" -eq 0 ] && [ "$note_rows" -eq 2 ]; then
        ok 'control: a dropped committed scan turns the retired-setting assertion red'
      else bad 'committed scan control' "$OUT"; fi ;;
    notes-control)
      if [ "$RC" -eq 0 ] && [ "$committed_rows" -eq 2 ] && [ "$note_rows" -eq 0 ]; then
        ok 'control: dropped classifier notes turn the queue-setting assertion red'
      else bad 'classifier notes control' "$OUT"; fi ;;
  esac
done
# change-class prints a queue-only line on every verdict. Only a cause that
# names the repository's settings joins Consumer settings: a clean consumer
# and a refresh whose own path is a queue path keep the section out. The
# control forwards every queue-only line.
for row in \
  'clean||' \
  'queue-path|queue-only: queue_only=true cause=queue-path path=.github/workflows/ci.yml glob=.github/workflows/*|' \
  'settings-unreadable|queue-only: queue_only=true cause=queue-settings-unreadable|- <code>queue-only: queue_only=true cause=queue-settings-unreadable</code>' \
  'forward-control||'; do
  IFS='|' read -r name notes expected <<<"$row"
  reset_default
  cp "$TMP/stale-runner" "$runner"
  rm -f -- "${repo:?}/kendex.settings.toml"
  if [ "$name" = forward-control ]; then
    file_edit "$repo" refresh/refresh-consumer.sh 1 \
      "cause=queue-list-undeclared' \\|" \
      "s/'queue-only: '\\*' cause=queue-list-undeclared'/'queue-only: '*/"
  fi
  commit "$repo"
  git -C "$repo" push -q origin main
  : >"$TMP/state/calls"
  CLASS_NOTES="$notes"
  run_refresh "notes-$name" pass render
  unset CLASS_NOTES
  rows="$(grep -F -- '- <code>' "$TMP/state/body")" || rows=""
  if [ "$name" = forward-control ]; then
    if [ "$RC" -eq 0 ] && grep -qxF '## Consumer settings' "$TMP/state/body"; then
      ok 'control: forwarding every queue-only line turns the clean-consumer assertion red'
    else bad 'queue-only forwarding control' "$OUT"; fi
  elif [ -z "$expected" ]; then
    if refresh_class_matches render pushed cause=renders-match-their-sources PATCH &&
        ! grep -qxF '## Consumer settings' "$TMP/state/body" && [ -z "$rows" ]; then
      ok "$name classifier queue-only line adds no Consumer settings section"
    else bad "$name classifier queue-only line" "$OUT"; fi
  elif refresh_class_matches render pushed cause=renders-match-their-sources PATCH &&
      grep -qxF '## Consumer settings' "$TMP/state/body" && [ "$rows" = "$expected" ]; then
    ok "$name classifier queue-only line appears under Consumer settings"
  else bad "$name classifier queue-only line" "$OUT"; fi
done
# A report that cannot read the retired list stops before publication or
# merge changes.
for mode in refusal refusal-control; do
  reset_default
  cp "$TMP/stale-runner" "$runner"
  rm -f -- "${repo:?}/refresh/retired-settings.json"
  if [ "$mode" = refusal-control ]; then
    file_edit "$repo" refresh/refresh-consumer.sh 1 \
      'refresh-error=settings-report' '/refresh-error=settings-report/{n;s/exit 1/: # exit 1/;}'
  fi
  commit "$repo"
  git -C "$repo" push -q origin main
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || exit 1
  : >"$TMP/state/calls"
  run_refresh "unreadable-$mode" pass render
  if [ "$mode" = refusal ]; then
    if refresh_stopped_at_settings "$before" "refresh-error=settings-report value=$repo/refresh/refresh-report.py"; then
      ok 'an unreadable retired list stops before publication or merge changes'
    else bad 'unreadable retired list refusal' "$OUT"; fi
  elif [ "$RC" -eq 0 ] && ! refresh_stopped_at_settings "$before" "refresh-error=settings-report value=$repo/refresh/refresh-report.py"; then
    ok 'control: a dropped report refusal publishes without the report'
  else bad 'report refusal control' "$OUT"; fi
done
reset_default
cp "$TMP/stale-runner" "$runner"
cp "$REFRESH_DIR/retired-settings.json" "$repo/refresh/retired-settings.json"
cp "$TMP/models-settings" "$repo/kendex.settings.toml"
commit "$repo"
git -C "$repo" push -q origin main

# The engine leaves the old source in the committed lock and its selected
# catalog in the rendered lock. The release tree stays older than both.
mkdir -p "$TMP/report-release" "$CATALOG/skills/harness-ci" "$CATALOG/skills/orch"
cp -RL "$repo/refresh" "$repo/skills" "$TMP/report-release/"
file_edit "$TMP/report-release" refresh/refresh-report.py 1 'https://github.com/vanillagreencom/kendex.git' \
  "s|https://github.com/vanillagreencom/kendex.git|$CATALOG|"
classifier_entry='KEN-5872: Markdown takes the cheapest change class'
field_entry='KEN-5807: The lane-host protocol names the 5-hour window per account'
manifest_entry='Add the review helper to the default bundle'
changelog_entry='- The lane host reports each account window.'
overflow_marker='END OF LONG CATCH-UP REPORT'
printf '%s\n' 'old classifier' >"$CATALOG/skills/harness-ci/classifier"
git -C "$CATALOG" add -A
git -C "$CATALOG" commit -qm 'Older catalog entry outside the recorded range'
catalog_before="$(git -C "$CATALOG" rev-parse HEAD)"
printf '%s\n' 'new classifier' >"$CATALOG/skills/harness-ci/classifier"
git -C "$CATALOG" add -A
git -C "$CATALOG" commit -qm "$classifier_entry (#123)"
printf '%s\n' 'window_5h' >"$CATALOG/skills/orch/account-field"
printf '# Changelog\n\n%s Closes #124.\n' "$changelog_entry" >"$CATALOG/CHANGELOG.md"
git -C "$CATALOG" add -A
git -C "$CATALOG" commit -qm "$field_entry"
printf '%s\n' '[bundles.review]' >"$CATALOG/kendex.toml"
git -C "$CATALOG" add -A
git -C "$CATALOG" commit -qm "$manifest_entry"
catalog_after="$(git -C "$CATALOG" rev-parse HEAD)"
printf '%s\n' 'later classifier' >"$CATALOG/skills/harness-ci/classifier"
git -C "$CATALOG" add -A
git -C "$CATALOG" commit -qm 'Newer catalog entry outside the recorded range'
python3 -c 'import sys; print("- " + "entry " * 30000 + sys.argv[1])' "$overflow_marker" >>"$CATALOG/CHANGELOG.md"
git -C "$CATALOG" add -A
git -C "$CATALOG" commit -qm 'Catalog entries accumulated over a long catch-up interval'
catalog_catchup="$(git -C "$CATALOG" rev-parse HEAD)"

saved_runner="$runner"
for report_case in pull landed catch-up; do
  reset_default
  route=pull
  catalog_tip="$catalog_after"
  retired_key=PR_REVIEW_GATE
  case "$report_case" in
    landed) route=landed ;;
    catch-up) catalog_tip="$catalog_catchup" ;;
  esac
  printf 'schema = 7\n[sources.kendex]\nrepo = "vanillagreencom/kendex"\n' >"$repo/kendex.toml"
  printf '[env]\n%s = "on"\n' "$retired_key" >"$repo/kendex.settings.toml"
  rm -f -- "$repo/.fixture-render-writes"
  [ "$route" != landed ] || printf 'rendered.md\n' >"$repo/.fixture-render-writes"
  for record in ".kendex-lock.json:$catalog_before" ".fixture-render-lock:$catalog_tip"; do
    jq -cn --arg commit "${record#*:}" \
      '{version:12,installations:{},entries:{},sources:{kendex:{repo:"VanillaGreenCom/kendex",commit:$commit}}}' \
      >"$repo/${record%%:*}"
  done
  commit "$repo"
  git -C "$repo" push -q origin main
  land_base="$(git --git-dir="$TMP/remote" rev-parse refs/heads/main)"
  land_rolling="$(git --git-dir="$TMP/remote" rev-parse --verify --quiet refs/heads/kendex/refresh)" || land_rolling=""
  : >"$TMP/state/calls"
  rm -f -- "$TMP/state/body"
  runner="$TMP/report-release/refresh/refresh-consumer.sh"
  if [ "$route" = landed ]; then
    : >"$TMP/state/pr"
    LAND_TOKEN=land-token LAND_CONFIGURED=true
  fi
  run_refresh "catalog-report-$report_case" pass render
  unset LAND_TOKEN LAND_CONFIGURED
  report="$TMP/state/body"
  if [ "$route" = landed ]; then
    report="$TMP/state/landed-report"
    git --git-dir="$TMP/remote" log -1 --format=%B refs/heads/main >"$report"
  fi
  if ! land_matches "$route" render '' ''; then
    bad "$report_case publishes by its existing route" "$OUT"
  elif grep -qxF '## Consumer settings' "$report" &&
      grep -qF -- "- <code>$retired_key</code>:" "$report"; then
    ok "$report_case reports the expected retired key"
  else bad "$report_case retired settings report" "$OUT"; fi
  if [ "$report_case" = catch-up ]; then
    published="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
    commit_report="$TMP/state/catchup-commit"
    git --git-dir="$TMP/remote" log -1 --format=%B "$published" >"$commit_report"
    if [ -f "$report" ] && [ "$(wc -c <"$report")" -le 65536 ] &&
        grep -Fq "https://github.com/acme/test/commit/$published" "$report" &&
        grep -Fq -- "$overflow_marker" "$commit_report" &&
        [ "$(wc -c <"$commit_report")" -gt 131072 ]; then
      ok 'catch-up pull request points to the complete report in its published commit'
    else bad 'catch-up pull request report overflow' "$OUT"; fi
    report="$commit_report"
  fi
  if [ -f "$report" ] &&
      grep -qxF '## Kendex changelog' "$report" &&
      grep -qF -- "$classifier_entry (kendex reference 123)" "$report" &&
      grep -qF -- "$field_entry" "$report" &&
      grep -qF -- "$manifest_entry" "$report" &&
      grep -qF -- "$changelog_entry Closes kendex reference 124." "$report" &&
      ! grep -qE '#12[34]|Older catalog entry outside the recorded range' "$report" &&
      { [ "$report_case" = catch-up ] || ! grep -qF 'Newer catalog entry outside the recorded range' "$report"; } &&
      { [ "$report_case" != pull ] || ! grep -qF '/commit/' "$report"; }; then
    ok "$report_case reports the exact catalog interval"
  else bad "$report_case changelog from recorded commits" "$OUT"; fi
  if [ "$report_case" = catch-up ] && [ "$RC" -eq 0 ]; then
    : >"$TMP/state/pr-draft"
    for retained_report in missing warning extended matching; do
      reset_default
      case "$retained_report" in
        missing) printf 'chore: refresh kendex renders\n' >"$TMP/retained-message" ;;
        warning)
          printf 'chore: refresh kendex renders\n\n## Kendex changelog\n\nCould not read the recorded kendex catalog changes.\n' >"$TMP/retained-message" ;;
        extended)
          # An older commit can contain this entire report plus another range's warning.
          awk '/^## Consumer settings$/ {print "<p>Could not read kendex changes for an earlier range.</p>\n"} {print}' \
            "$commit_report" >"$TMP/retained-message" ;;
        matching)
          # The catalog report still matches if the settings in the commit differ.
          sed '/^## Consumer settings$/,$d' "$commit_report" >"$TMP/retained-message"
          printf '## Consumer settings\n\n- <code>OLD_SETTING</code>: retired; no package reads it.\n' >>"$TMP/retained-message" ;;
      esac
      retained="$(git -C "$repo" commit-tree "$published^{tree}" -p "$land_base" -F "$TMP/retained-message")"
      git -C "$repo" push -q --force origin "$retained:refs/heads/kendex/refresh"
      : >"$TMP/state/calls"
      rm -f -- "$TMP/state/body"
      run_refresh "catalog-report-$report_case" withheld render
      no_link_note='The full report exceeds GitHub’s limit.'
      expected_location="$no_link_note"
      unexpected_location='/commit/'
      if [ "$retained_report" = matching ]; then
        expected_location="https://github.com/acme/test/commit/$retained"
        unexpected_location="$no_link_note"
      fi
      if [ "$RC" -eq 0 ] && grep -qxF "refresh-state=held pr=1 class=render head=$retained" <<<"$OUT" &&
          [ -f "$TMP/state/body" ] && [ "$(wc -c <"$TMP/state/body")" -le 65536 ] &&
          grep -qF "$expected_location" "$TMP/state/body" &&
          ! grep -qF "$unexpected_location" "$TMP/state/body" &&
          ! grep -qE '^git push|^pr merge ' "$TMP/state/calls"; then
        ok "catch-up draft links only a matching retained catalog report ($retained_report)"
      else bad "catch-up draft report on a retained commit ($retained_report)" "$OUT"; fi
    done
    rm -f -- "$TMP/state/pr-draft"
  fi
  git --git-dir="$TMP/remote" update-ref refs/heads/main "$land_base"
done
runner="$saved_runner"
reset_default
rm -f -- "$repo/.fixture-render-lock" "$repo/.kendex-lock.json" "$repo/kendex.toml" "$repo/.fixture-render-writes"
cp "$TMP/models-settings" "$repo/kendex.settings.toml"
commit "$repo"
git -C "$repo" push -q origin main
printf '1\n' >"$TMP/state/pr"

# A consumer without committed settings keeps the clean body. A run with no
# render change opens no pull request, so its run summary carries the warning.
cp "$runner" "$TMP/summary-runner"
for mode in absent absent-control current current-control; do
  reset_default
  cp "$TMP/summary-runner" "$runner"
  case "$mode" in
    absent*) rm -f -- "$repo/kendex.settings.toml" ;;
    current*) printf '[env]\nPR_REVIEW_GATE = "on"\n' >"$repo/kendex.settings.toml" ;;
  esac
  case "$mode" in
    absent-control)
      file_edit "$repo" refresh/refresh-consumer.sh 1 \
        '^if \[ -f kendex\.settings\.toml \]; then$' 's/^if \[ -f kendex\.settings\.toml \]; then$/if true; then # &/' ;;
    current-control)
      python3 - "$runner" <<'CURRENT_SUMMARY_CONTROL'
from pathlib import Path
import sys
path = Path(sys.argv[1]).resolve()
text = path.read_text()
start = 'if [ "$publication_status" -eq 0 ]; then\n'
assert text.count(start) == 1
offset = text.index(start)
end = text.index('\nfi\n', offset) + len('\nfi\n')
current = text[offset:end]
old = '  [ -z "$settings_report" ] || '
assert current.count(old) == 1
changed = text[:offset] + current.replace(old, '  : # ' + old) + text[end:]
assert changed != text
path.write_text(changed)
CURRENT_SUMMARY_CONTROL
      ;;
  esac
  commit "$repo"
  git -C "$repo" push -q origin main
  rm -f -- "$repo/.env.local"
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  : >"$TMP/state/calls"
  case "$mode" in
    absent*) run_refresh stale pass render ;;
    current*) run_refresh current pass render ;;
  esac
  case "$mode" in
    absent)
      if [ "$RC" -eq 0 ] && cmp -s "$TMP/clean-body" "$TMP/state/body"; then
        ok 'absent committed settings leave the whole body unchanged'
      else bad 'absent committed settings body' "$OUT"; fi ;;
    absent-control)
      if refresh_stopped_at_settings "$before" "refresh-error=settings-extraction value=$repo/kendex.settings.toml"; then
        ok 'control: an unguarded scan of absent settings turns the clean-body assertion red'
      else bad 'absent settings guard control' "$OUT"; fi ;;
    current)
      if [ "$RC" -eq 0 ] && grep -qxF 'refresh-state=current pr=none class=none' <<<"$OUT" &&
          grep -qxF 'Engine version: `kendex 7.8.9 (release-build)`.' "$TMP/state/summary" &&
          grep -qF -- '<code>PR_REVIEW_GATE</code>' "$TMP/state/summary"; then
        ok 'a run with no render change reports a retired setting in its run summary'
      else bad 'no-change retired-setting summary' "$OUT"; fi ;;
    current-control)
      if [ "$RC" -eq 0 ] && grep -qxF 'refresh-state=current pr=none class=none' <<<"$OUT" &&
          ! grep -qF '<code>PR_REVIEW_GATE</code>' "$TMP/state/summary"; then
        ok 'control: a dropped summary append turns the no-change warning assertion red'
      else bad 'no-change summary append control' "$OUT"; fi ;;
  esac
done
reset_default
cp "$TMP/summary-runner" "$runner"
cp "$TMP/models-settings" "$repo/kendex.settings.toml"
commit "$repo"
git -C "$repo" push -q origin main
# The setting-fixture commits changed the rolling head used by later rows.
first="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
reset_default
run_refresh bad-verify fail render
after="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
if [ "$RC" -ne 0 ] && [ "$after" = "$first" ]; then ok 'bad-verify refuses before push'; else bad 'bad-verify refuses before push' "$OUT"; fi
# A pull request a held run drafted is marked ready by the next run whose
# verify passes, before that run arms it.
cp "$TMP/state/pr" "$TMP/saved-pr"
reset_default
printf '1\n' >"$TMP/state/pr"
: >"$TMP/state/pr-draft"
: >"$TMP/state/calls"
run_refresh draft-ready pass render
ready_line="$(grep -nxF 'pr ready 1 --repo acme/test' "$TMP/state/calls" | cut -d: -f1 || true)"
arm_line="$(grep -n '^pr merge 1 --repo acme/test --auto ' "$TMP/state/calls" | cut -d: -f1 || true)"
if [ "$RC" -eq 0 ] && grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT" &&
    [ -n "$ready_line" ] && [ -n "$arm_line" ] && [ "$ready_line" -lt "$arm_line" ] &&
    ! grep -qF -- '--undo' "$TMP/state/calls"; then
  ok 'a passing run marks a drafted rolling pull request ready before it arms it'
else bad 'drafted pull request ready' "$OUT"; fi
rm -f -- "${TMP:?}/state/pr-draft"
cp "$TMP/saved-pr" "$TMP/state/pr"
# A declaration deleted from kendex.toml by hand leaves a file refresh keeps
# and verify fails on. The runner's apply after refresh removes it, so the
# deletion lands in the rolling pull request before the verify that gates
# publication; the control drops the apply. A failed apply stops the run before
# publication; its control drops the refusal.
cp "$runner" "$TMP/apply-runner"
for row in apply apply-control apply-failure apply-failure-control; do
  reset_default
  cp "$TMP/apply-runner" "$runner"
  case "$row" in
    apply | apply-control)
      mkdir -p "$repo/.claude/hooks"
      printf 'leftover\n' >"$repo/.claude/hooks/leftover.sh" ;;
    *) rm -f -- "${repo:?}/.claude/hooks/leftover.sh" ;;
  esac
  case "$row" in
    apply-control)
      file_edit "$repo" refresh/refresh-consumer.sh 1 \
        '^kendex apply --scope project --yes --leave' 's/^kendex apply /: # &/' ;;
    apply-failure-control)
      file_edit "$repo" refresh/refresh-consumer.sh 1 \
        'refresh-error=apply' '/refresh-error=apply/{n;s/exit 1/: # exit 1/;}' ;;
  esac
  commit "$repo"
  git -C "$repo" push -q origin main
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || exit 1
  : >"$TMP/state/calls"
  : >"$TMP/state/kendex"
  case "$row" in apply-failure*) APPLY_EXIT=5 ;; esac
  run_refresh "apply-$row" pass render
  unset APPLY_EXIT
  after="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || exit 1
  # The kendex calls in order, without their arguments.
  calls="$(awk '{ print $1 }' "$TMP/state/kendex" | tr '\n' ' ')"
  case "$row" in
    apply)
      if [ "$RC" -eq 0 ] && [ "$calls" = 'apply help refresh apply verify --version ' ] &&
          grep -qxF 'apply --scope project --yes --leave' "$TMP/state/kendex" &&
          [ "$after" != "$before" ] &&
          ! git --git-dir="$TMP/remote" cat-file -e refs/heads/kendex/refresh:.claude/hooks/leftover.sh 2>/dev/null; then
        ok 'apply after refresh removes a leftover in the rolling pull request before the gating verify'
      else bad 'leftover apply' "$OUT"; fi ;;
    apply-control)
      if [ "$RC" -ne 0 ] && [ "$after" = "$before" ] &&
          ! grep -qE '^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls"; then
        ok 'control: a runner without the apply fails verify on the leftover and publishes nothing'
      else bad 'apply control' "$OUT"; fi ;;
    apply-failure)
      if [ "$RC" -eq 1 ] && grep -qxF 'refresh-error=apply value=5' <<<"$OUT" &&
          [ "$calls" = 'apply help refresh apply ' ] && [ "$after" = "$before" ] &&
          ! grep -qE '^git push$|^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls"; then
        ok 'a failed apply stops the run before publication'
      else bad 'apply failure' "$OUT"; fi ;;
    apply-failure-control)
      if [ "$RC" -eq 0 ] && [ "$after" != "$before" ]; then
        ok 'control: a dropped apply refusal publishes'
      else bad 'apply refusal control' "$OUT"; fi ;;
  esac
done
reset_default
cp "$TMP/apply-runner" "$runner"
rm -f -- "${repo:?}/.claude/hooks/leftover.sh"
commit "$repo"
git -C "$repo" push -q origin main
# Every changed publication updates the body with the current class and arms
# the head it published; each row starts
# unarmed, so an arm a previous row left cannot answer for it.
for row in \
  'standard|open|cause=excluded-path path=.agents/skills/commit-guards/scripts/install-git-hooks glob=*skills/commit-guards/scripts/*' \
  'render|update|cause=renders-match-their-sources' \
  'standard|update|cause=excluded-path path=.agents/skills/commit-guards/scripts/install-git-hooks glob=*skills/commit-guards/scripts/*' \
  'trivial|update|cause=documentation-paths lines=8' \
  'micro|update|cause=production-within-micro production=8' \
  'small|update|cause=production-within-small subsystem=skills' \
  'render|update|cause=renders-match-their-sources'; do
  IFS='|' read -r class mode CLASS_REASON <<<"$row"
  state=pushed; method=PATCH
  rm -f -- "$TMP/state/armed"
  if [ "$mode" = open ]; then
    : >"$TMP/state/pr"
    method=POST
  fi
  : >"$TMP/state/calls"
  reset_default
  content="class-$class"
  run_refresh "$content" pass "$class"
  if refresh_class_matches "$class" "$state" "$CLASS_REASON" "$method"; then
    ok "$class $mode publishes its class and cause and arms its head"
  else bad "$class $mode class publication" "$OUT"; fi
done
# A standard fallback publishes with full review and CI, including when the
# rolling pull request already exists. Restore the old refusal as its control.
reset_default
cp "$runner" "$TMP/class-runner"
for row in \
  'open|none|cause=paths-unread' \
  'update|none|cause=render-path-unowned path=.github/copilot-instructions.md' \
  'update|old-refusal|cause=paths-unread'; do
  IFS='|' read -r mode mutation CLASS_REASON <<<"$row"
  reset_default
  cp "$TMP/class-runner" "$runner"
  if [ "$mutation" = old-refusal ]; then
    python3 - "$runner" <<'OLD_CLASS_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
old = '''    { [[ "$class_line" != "class: class=$class measured=true "* ]] &&
      { [ "$class" != standard ] || [[ "$class_line" != "class: class=standard measured=false "* ]]; }; }'''
assert s.count(old) == 1
changed = '# ' + old.replace('\n', '\n# ') + '\n' + s.replace(old, '    [[ "$class_line" != "class: class=$class measured=true "* ]]')
assert changed != s
p.write_text(changed)
OLD_CLASS_CONTROL
  fi
  commit "$repo"
  git -C "$repo" push -q origin main
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  method=PATCH
  if [ "$mode" = open ]; then : >"$TMP/state/pr"; method=POST; fi
  : >"$TMP/state/calls"
  MEASURED=false; CLASS_EXIT=0
  run_refresh "fallback-$mode-$mutation" pass standard
  if [ "$mutation" = none ]; then
    published="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
    if refresh_class_matches standard pushed "$CLASS_REASON" "$method" false &&
        [ "$published" != "$before" ] &&
        [ "$(git --git-dir="$TMP/remote" show "$published:rendered.txt")" = "fallback-$mode-$mutation" ]; then
      ok "an unmeasured standard $mode publishes its renders and class"
    else bad "unmeasured standard $mode publication" "$OUT"; fi
  elif refresh_stopped_at_class "$before" &&
      ! refresh_class_matches standard pushed "$CLASS_REASON" "$method" false; then
    ok 'control: the old measurement refusal stops standard publication'
  else bad 'old measurement refusal control' "$OUT"; fi
done
reset_default
cp "$TMP/class-runner" "$runner"
commit "$repo"
git -C "$repo" push -q origin main
# A name accepted by kendex can contain text that resembles protocol fields.
# Only the leading measured field can authorize a narrower class.
for row in \
  'unmeasured-render|render|false|0|cause=paths-unread' \
  'false-marker|render|false|0|cause=render-path-unowned path=.claude/skills/helper measured=true extra/SKILL.md' \
  'call-failed|standard|true|2|cause=paths-unread' \
  'missing-line|missing-line|true|0|cause=paths-unread'; do
  IFS='|' read -r name class MEASURED CLASS_EXIT CLASS_REASON <<<"$row"
  reset_default
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  : >"$TMP/state/calls"
  run_refresh "$name" pass "$class"
  if refresh_stopped_at_class "$before"; then ok "$name stops before publication"; else bad "$name class stop" "$OUT"; fi
done
# Each class rule has a control on a disposable runner. Keeping the matched
# condition as a comment proves that its behavior, not its spelling, matters.
reset_default
cp "$runner" "$TMP/class-runner"
for mutation in measured disable; do
  cp "$TMP/class-runner" "$runner"
  python3 - "$runner" "$mutation" <<'CLASS_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
mutations = {
 'measured': ('[[ "$class_line" != "class: class=$class measured=true "* ]]', '[[ " $class_line " != *\' measured=true \'* ]]'),
 'disable': ('rg_arm_published_head "$GH_REPO" "$pr" "$head" "$merge_method" "$merge_route" || arm_status=$?', 'if [ "$class" = render ]; then\n  rg_arm_published_head "$GH_REPO" "$pr" "$head" "$merge_method" "$merge_route" || arm_status=$?\nelse\n  RG_ARM_RESULT=matched; RG_ARM_SEEN="$head"\n  gh pr merge "$pr" --repo "$GH_REPO" --disable-auto\nfi'),
}
old, new = mutations[sys.argv[2]]
assert s.count(old) == 1
changed = '# ' + old.replace('\n', '\n# ') + '\n' + s.replace(old, new)
assert changed != s
p.write_text(changed)
CLASS_CONTROL
  git -C "$repo" add -A
  git -C "$repo" commit -qm 'mutate class rule'
  git -C "$repo" push -q origin main
  MEASURED=true; CLASS_EXIT=0
  case "$mutation" in
    measured) MEASURED=false; CLASS_REASON='cause=render-path-unowned path=.claude/skills/helper measured=true extra/SKILL.md' ;;
    disable) CLASS_REASON='cause=excluded-path path=.agents/skills/commit-guards/scripts/install-git-hooks glob=*skills/commit-guards/scripts/*' ;;
  esac
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  : >"$TMP/state/calls"
  class=standard
  [ "$mutation" != measured ] || class=render
  run_refresh "control-$mutation" pass "$class"
  if [ "$mutation" = disable ]; then
    if [ "$RC" -eq 1 ] && grep -qF 'refresh-error=arm-state pr=1 ' <<<"$OUT" &&
        grep -qxF 'pr merge 1 --repo acme/test --disable-auto' "$TMP/state/calls" &&
        ! refresh_class_matches standard pushed "$CLASS_REASON" PATCH; then
      ok 'control: a disabled standard class turns its arm assertion red'
    else bad 'standard disable control' "$OUT"; fi
  else
    if [ "$RC" -eq 0 ] && grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT" && ! refresh_stopped_at_class "$before"; then
      ok "control: $mutation bypass breaks the class stop assertion"
    else bad "$mutation class stop control" "$OUT"; fi
  fi
  reset_default
done
cp "$TMP/class-runner" "$runner"
git -C "$repo" add -A
git -C "$repo" commit -qm 'restore class rules'
git -C "$repo" push -q origin main
MEASURED=true; CLASS_EXIT=0; CLASS_REASON='cause=renders-match-their-sources'

# A catalog refresh can gain an inventoried render and rewrite bot outputs
# outside verify's positions. Exercise the real classifier on that same diff
# through the runner.
cp "$repo/.agents/skills/harness-ci/scripts/change-class" "$TMP/class-double"
cp "$repo/.kendex-generated.json" "$TMP/class-inventory"
cp -R "$SKILLS_DIR/harness-ci/." "$repo/.agents/skills/harness-ci/"
cp "$repo/.agents/skills/harness-ci/scripts/change-class" "$TMP/class-proof-script"
cp "$repo/.agents/skills/change-scope/scripts/change-scope" "$TMP/class-proof-scope"
printf '[".kendex-generated.json","rendered.txt"]\n' >"$repo/.kendex-generated.json"
mkdir -p "$repo/.github"
printf 'old bot instructions\n' >"$repo/.github/copilot-instructions.md"
for row in \
  'clean|none' \
  'clean|original' \
  'verify-not-clean|none' \
  'paths-unread|none'; do
  IFS='|' read -r proof control <<<"$row"
  cp "$TMP/class-proof-script" "$repo/.agents/skills/harness-ci/scripts/change-class"
  cp "$TMP/class-proof-scope" "$repo/.agents/skills/change-scope/scripts/change-scope"
  cp "$TMP/class-runner" "$runner"
  if [ "$control" != none ]; then
    python3 - "$repo/.agents/skills/change-scope/scripts/change-scope" <<'PROOF_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
text = p.read_text()
old = '\n    RENDER_REFUSAL="cause=render-path-unowned path=$path"; RENDER_MEASURED=measured\n'
assert text.count(old) == 1, text.count(old)
changed = text.replace(old, old.replace('; RENDER_MEASURED=measured', ''))
p.write_text(changed)
PROOF_CONTROL
  fi
  commit "$repo"
  git -C "$repo" push -q origin main
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  printf '%s\n' "$proof" >"$TMP/state/classifier-proof"
  : >"$TMP/state/calls"
  run_refresh "proof-$proof-$control" pass standard
  expected_measured=true
  CLASS_REASON='cause=render-path-unowned path=.github/copilot-instructions.md'
  case "$proof:$control" in
    clean:original) expected_measured=false ;;
    verify-not-clean:*) expected_measured=false; CLASS_REASON='cause=verify-not-clean checked=3 failed=1' ;;
    paths-unread:*) expected_measured=false ;;
  esac
  published="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  if [ "$proof" = paths-unread ]; then
    proof_base="$(git -C "$repo" rev-parse main)"
    CLASS_REASON="cause=unreadable-diff range=$proof_base...$published"
  fi
  if refresh_class_matches standard pushed "$CLASS_REASON" PATCH "$expected_measured" &&
      [ "$published" != "$before" ] &&
      git --git-dir="$TMP/remote" show "$published:.kendex-generated.json" |
        jq -e 'index(".agents/skills/probe/SKILL.md") != null' >/dev/null &&
      [ "$(git --git-dir="$TMP/remote" show "$published:.github/copilot-instructions.md")" = 'refreshed bot instructions' ]; then
    ok "$proof $control publishes standard with the real classifier"
  else bad "$proof $control real classifier publication" "$OUT"; fi
  reset_default
done
# A checked-in classifier can refuse the very refresh that would replace it.
# Judge the same consumer with the actual release classifier, then with the
# retired inline workflow's preserved default-branch scripts.
reset_default
mkdir -p "$TMP/judging-release/skills"
cp -R "$PRISTINE/.agents/skills/github" "$TMP/judging-release/skills/github"
cp -R "$REFRESH_DIR" "$TMP/judging-release/refresh"
cp -R "$SKILLS_DIR/github-repository-settings" "$TMP/judging-release/skills/github-repository-settings"
cp -R "$SKILLS_DIR/harness-ci" "$TMP/judging-release/skills/harness-ci"
cp -R "$SKILLS_DIR/change-scope" "$TMP/judging-release/skills/change-scope"
cp -R "$SKILLS_DIR/orch" "$TMP/judging-release/skills/orch"
printf '#!/usr/bin/env bash\nset -euo pipefail\n: >"$TEST_STATE/adopted"\n' >"$TMP/judging-release/refresh/adopt-refresh.sh"
chmod +x "$TMP/judging-release/refresh/adopt-refresh.sh"
cp "$TEST_DIR/fixtures/stale-change-class" "$repo/.agents/skills/harness-ci/scripts/change-class"
chmod +x "$repo/.agents/skills/harness-ci/scripts/change-class"
historical_refresh_files a75766f9d "$TMP/retired-inline-source" skills/review-gate
inline_package="$TMP/retired-inline-source/skills/review-gate"
cp -R "$inline_package/scripts" "$inline_package/retired-settings.json" "$repo/.agents/skills/review-gate/"
cp "$TMP/judging-release/refresh/adopt-refresh.sh" "$repo/.agents/skills/review-gate/scripts/adopt-refresh.sh"
printf '[".github/copilot-instructions.md",".kendex-generated.json","rendered.txt"]\n' >"$repo/.kendex-generated.json"
# This consumer installs no orch; the release runner reads orch from its own tree.
mv -- "$repo/.agents/skills/orch" "$TMP/consumer-orch"
commit "$repo"
git -C "$repo" push -q origin main
git -C "$repo" worktree add --detach "$TMP/retired-inline" HEAD
printf 'owned-clean\n' >"$TMP/state/classifier-proof"
# The rolling branch proposes scripts that must never judge their own PR.
git -C "$repo" checkout -q -B kendex/refresh main
for path in harness-ci/scripts/change-class review-gate/scripts/refresh-consumer.sh; do
  printf '#!/usr/bin/env bash\n: >"$TEST_STATE/judging-hostile"\nexit 89\n' >"$repo/.agents/skills/$path"
done
commit "$repo"
git -C "$repo" push -q --force origin kendex/refresh
reset_default
for route in release retired-inline; do
  reset_default
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  : >"$TMP/state/calls"
  if [ "$route" = release ]; then
    runner="$TMP/judging-release/refresh/refresh-consumer.sh"
  else
    runner="$TMP/retired-inline/.agents/skills/review-gate/scripts/refresh-consumer.sh"
  fi
  run_refresh "stale-classifier-$route" pass render
  if [ "$route" = release ]; then
    if refresh_class_matches render pushed 'cause=renders-match-their-sources' PATCH &&
        ! grep -q '^refresh-error=read value=class$' <<<"$OUT" &&
        [ ! -e "$TMP/state/judging-hostile" ]; then
      ok 'the release classifier publishes render measured=true despite the stale checked-in classifier'
    else bad 'release classifier stale-consumer delivery' "$OUT"; fi
  elif refresh_stopped_at_class "$before" &&
      grep -qxF 'class: class=standard measured=false cause=render-path-unowned path=.github/copilot-instructions.md' <<<"$OUT"; then
    ok 'control: the retired inline shape stops the same fixture at refresh-error=read value=class'
  else bad 'retired inline stale-classifier control' "$OUT"; fi
done
runner="$repo/refresh/refresh-consumer.sh"
reset_default
rm -- "$repo/.agents/skills/review-gate/scripts/refresh-consumer.sh" "$repo/.agents/skills/review-gate/scripts/adopt-refresh.sh"
rm -f -- "$TMP/state/classifier-proof"
mv -- "$TMP/consumer-orch" "$repo/.agents/skills/orch"
cp "$TMP/class-double" "$repo/.agents/skills/harness-ci/scripts/change-class"
cp "$TMP/class-inventory" "$repo/.kendex-generated.json"
cp "$TMP/class-runner" "$runner"
rm -f -- "$repo/.github/copilot-instructions.md"
commit "$repo"
git -C "$repo" push -q origin main
CLASS_REASON='cause=renders-match-their-sources'

# A remote head can change after the runner reads its lease. The real Git
# remote must keep the competitor, with no pull request or merge call.
for row in lease lease-control; do
  reset_default
  runner="$repo/refresh/refresh-consumer.sh"
  if [ "$row" = lease-control ]; then
    python3 - "$runner" <<'LEASE_CONTROL'
from pathlib import Path
import sys
p=Path(sys.argv[1]).resolve(); s=p.read_text()
old='"--force-with-lease=refs/heads/kendex/refresh:$old"'; assert s.count(old)==1
changed='# '+old+'\n'+s.replace(old,'--force'); assert changed != s; p.write_text(changed)
LEASE_CONTROL
    commit "$repo"
    git -C "$repo" push -q origin main
  fi
  LEASE_RACE=1
  : >"$TMP/state/calls"
  run_refresh "$row" pass render
  after="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
  competing="$(cat "$TMP/state/competing")"
  if [ "$row" = lease ]; then
    if [ "$RC" -ne 0 ] && [ "$after" = "$competing" ] &&
        ! grep -qE '^api --method (POST|PATCH)|^pr merge .*--auto' "$TMP/state/calls"; then
      ok 'lease refuses a competing remote head before publication'
    else bad 'lease competing head' "$OUT"; fi
  elif [ "$RC" -eq 0 ] && [ "$after" != "$competing" ]; then
    ok 'control: force without lease replaces the competing head'
  else bad 'lease control' "$OUT"; fi
  unset LEASE_RACE
  reset_default
  cp "$TMP/class-runner" "$runner"
  commit "$repo"
  git -C "$repo" push -q origin main
done
# GitHub can own the rolling branch after fetch, even with serialized runs.
# Every state fixture is consumed only after the Git push refusal.
# A GH006 merge-queue refusal defers queued even when the read answers active
# or armed. Any other refusal of an armed pull request is a push failure.
cp "$runner" "$TMP/push-runner"
push_head="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)"
for row in \
  'queued|queued|OPEN|true|false|present|0|queued' \
  'queue-refusal-active|queued|OPEN|false|false|present|0|queued' \
  'queue-refusal-armed|queued|OPEN|false|true|present|0|queued' \
  'merged-deleted|deleted|MERGED|false|false|gone|0|merged' \
  'closed|queued|CLOSED|false|false|present|0|closed' \
  'branch-gone|deleted|OPEN|false|false|gone|0|branch-gone' \
  'genuine-failure|failure|OPEN|false|false|present|1|active' \
  'armed-failure|failure|OPEN|false|true|present|1|armed' \
  'branch-gone-no-pr|deleted|OPEN|false|false|gone|0|branch-gone' \
  'new-branch-failure|failure|OPEN|false|false|gone|1|active' \
  'query-failure|queued|OPEN|true|false|present|1|query' \
  'partial-response|queued|OPEN|true|false|present|1|output' \
  'missing-field|queued|OPEN|true|false|present|1|output' \
  'malformed-response|queued|OPEN|true|false|present|1|output'; do
  IFS='|' read -r name PUSH_MODE pr_state queued armed branch expected reason <<<"$row"
  reset_default
  git --git-dir="$TMP/remote" update-ref refs/heads/kendex/refresh "$push_head"
  printf '1\n' >"$TMP/state/pr"
  case "$name" in
    branch-gone-no-pr|new-branch-failure) : >"$TMP/state/pr" ;;
  esac
  if [ "$name" = new-branch-failure ]; then
    git --git-dir="$TMP/remote" update-ref -d refs/heads/kendex/refresh
  fi
  PUSH_QUERY=pass
  [ "$name" != query-failure ] || PUSH_QUERY=fail
  jq -cn --arg state "$pr_state" --argjson queued "$queued" --argjson armed "$armed" --arg branch "$branch" \
    '{data:{repository:{ref:(if $branch == "gone" then null else {target:{oid:"abc"}} end),pullRequest:{state:$state,isInMergeQueue:$queued,autoMergeRequest:(if $armed then {enabledAt:"2026-10-02T01:09:07Z"} else null end)}}}}' >"$TMP/state/push-state.json"
  case "$name" in
    branch-gone-no-pr|new-branch-failure) jq 'del(.data.repository.pullRequest)' "$TMP/state/push-state.json" >"$TMP/partial"; mv "$TMP/partial" "$TMP/state/push-state.json" ;;
    partial-response) jq '. + {errors:[{message:"permission denied"}]}' "$TMP/state/push-state.json" >"$TMP/partial"; mv "$TMP/partial" "$TMP/state/push-state.json" ;;
    missing-field) jq 'del(.data.repository.pullRequest.isInMergeQueue)' "$TMP/state/push-state.json" >"$TMP/partial"; mv "$TMP/partial" "$TMP/state/push-state.json" ;;
    malformed-response) printf 'not-json\n' >"$TMP/state/push-state.json" ;;
  esac
  starts=2
  if [ ! -s "$TMP/state/pr" ]; then
    starts=1
    [ "$name" != new-branch-failure ] || starts=0
  fi
  : >"$TMP/state/calls"
  run_refresh "push-$name" pass render
  if refresh_push_matches "$expected" "$reason" "$starts"; then ok "$name post-refusal state"; else bad "$name post-refusal state" "$OUT"; fi
  # Each acceptance path and the failure path has a planted behavior defect.
  # Copies keep the tracked script untouched and retain the matched condition.
  mutations=""
  case "$name" in
    queued) mutations='defer ordering queue-field' ;;
    queue-refusal-active) mutations=refusal-text ;;
    queue-refusal-armed) mutations=refusal-armed ;;
    merged-deleted) mutations=defer ;;
    genuine-failure) mutations=fail-open ;;
    armed-failure) mutations=armed-defer ;;
    new-branch-failure) mutations=no-old ;;
    query-failure) mutations=query-open ;;
    partial-response) mutations=output-open ;;
  esac
  for mutation in $mutations; do
    reset_default
    python3 - "$runner" "$mutation" <<'PUSH_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
mutations = {
    'defer': ('      queued | merged | closed | branch-gone)', '      no-push-defer)'),
    'fail-open': ('      queued | merged | closed | branch-gone)', '      *)'),
    'armed-defer': ('      queued | merged | closed | branch-gone)', '      queued | armed | merged | closed | branch-gone)'),
    'query-open': ("printf 'refresh-error=push-state value=query\\n' >&2\n    exit 1", "printf 'refresh-error=push-state value=query\\n' >&2\n    exit 0"),
    'output-open': ("printf 'refresh-error=push-state value=output\\n' >&2\n    exit 1", "printf 'refresh-error=push-state value=output\\n' >&2\n    exit 0"),
    'ordering': ('  push_status=0', "  gh api graphql -f query='query { viewer { login } }'\n  push_status=0"),
    'queue-field': ('state isInMergeQueue autoMergeRequest { enabledAt }', 'state autoMergeRequest { enabledAt }'),
    'no-old': ('elif .ref == null and $old != "" then "branch-gone"', 'elif .ref == null then "branch-gone"'),
    'refusal-text': ('        case "$reason" in active | armed) reason=queued ;; esac ;;', '        : ;;'),
    'refusal-armed': ('        case "$reason" in active | armed) reason=queued ;; esac ;;', '        case "$reason" in active) reason=queued ;; esac ;;'),
}
old, new = mutations[sys.argv[2]]
if sys.argv[2] in ('defer', 'fail-open', 'armed-defer'):
    # Bind this mutation to the push-refusal branch, not its pre-push read.
    suffix = "\n        printf 'refresh-state=deferred reason=%s\\n' \"$reason\"\n        exit 0 ;;\n    esac\n    printf 'refresh-error=push"
    old += suffix
    new += suffix
assert s.count(old) == 1
if sys.argv[2] == 'queue-field':
    # Retain the selection outside the query argument, not in its payload.
    changed = s.replace(old, new) + '\n# ' + old + '\n'
else:
    changed = s.replace(old, '# ' + old.replace('\n', '\n# ') + '\n' + new)
assert changed != s
p.write_text(changed)
PUSH_CONTROL
    commit "$repo"
    git -C "$repo" push -q origin main
    git --git-dir="$TMP/remote" update-ref refs/heads/kendex/refresh "$push_head"
    if [ "$name" = new-branch-failure ]; then
      git --git-dir="$TMP/remote" update-ref -d refs/heads/kendex/refresh
    fi
    : >"$TMP/state/calls"
    printf '1\n' >"$TMP/state/pr"
    case "$name" in
      branch-gone-no-pr|new-branch-failure) : >"$TMP/state/pr" ;;
    esac
    run_refresh "control-$name" pass render
    if ! refresh_push_matches "$expected" "$reason" "$starts"; then ok "control: $name $mutation assertion turns red"; else bad "$name $mutation push control" "$OUT"; fi
    reset_default
    cp "$TMP/push-runner" "$runner"
    commit "$repo"
    git -C "$repo" push -q origin main
  done
done
unset PUSH_MODE PUSH_QUERY
reset_default
git --git-dir="$TMP/remote" update-ref refs/heads/kendex/refresh "$push_head"
printf '{"data":{"repository":{"ref":{"target":{"oid":"abc"}},"pullRequest":{"state":"OPEN","isInMergeQueue":false,"autoMergeRequest":null}}}}\n' >"$TMP/state/push-state.json"
CLASS_REASON='cause=renders-match-their-sources'
reset_default
git --git-dir="$TMP/remote" update-ref refs/heads/kendex/refresh "$push_head"
printf '{"data":{"repository":{"ref":{"target":{"oid":"abc"}},"pullRequest":{"state":"OPEN","isInMergeQueue":false,"autoMergeRequest":null}}}}\n' >"$TMP/state/push-state.json"
# The run reads the open rolling pull request once at start. A queued, merged
# or closed one ends the run before the refresh; an active one goes on, and
# an armed one goes on once disarmed. The queued push row above starts active
# and enters the queue before the push, which the post-refusal read defers.
cp "$runner" "$TMP/start-runner"
for row in \
  'queued|OPEN|true|false|pass|0|queued' \
  'merged|MERGED|false|false|pass|0|merged' \
  'closed|CLOSED|false|false|pass|0|closed' \
  'armed|OPEN|false|true|pass|0|armed' \
  'armed-disarm-refused|OPEN|false|true|pass|1|disarm' \
  'active|OPEN|false|false|pass|0|active' \
  'query-failure|OPEN|false|false|fail|1|query'; do
  IFS='|' read -r name pr_state queued armed START_QUERY expected reason <<<"$row"
  jq -cn --arg state "$pr_state" --argjson queued "$queued" --argjson armed "$armed" \
    '{data:{repository:{ref:{target:{oid:"abc"}},pullRequest:{state:$state,isInMergeQueue:$queued,autoMergeRequest:(if $armed then {enabledAt:"2026-10-02T01:09:07Z"} else null end)}}}}' >"$TMP/state/start-state.json"
  DISARM_MODE=pass
  [ "$name" != armed-disarm-refused ] || DISARM_MODE=refused
  case "$name" in
    queued) controls=no-defer ;;
    armed) controls=no-disarm ;;
    armed-disarm-refused) controls=disarm-open ;;
    *) controls="" ;;
  esac
  for mutation in none $controls; do
    reset_default
    if [ "$mutation" != none ]; then
      python3 - "$runner" "$mutation" <<'START_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
old, new = {
    'no-defer': ('    queued | merged | closed | branch-gone)\n      printf', '    no-start-defer)\n      printf'),
    'no-disarm': ('    if [ "$reason" = armed ] && ! gh pr merge', '    if false && ! gh pr merge'),
    'disarm-open': ('" >&2\n          exit 1 ;;\n      esac\n    fi', '" >&2 ;;\n      esac\n    fi'),
}[sys.argv[2]]
assert s.count(old) == 1
changed = s.replace(old, new) + '\n# ' + old.split('\n')[0] + '\n'
assert changed != s
p.write_text(changed)
START_CONTROL
      commit "$repo"
      git -C "$repo" push -q origin main
    fi
    git --git-dir="$TMP/remote" update-ref refs/heads/kendex/refresh "$push_head"
    printf '1\n' >"$TMP/state/pr"
    : >"$TMP/state/calls"
    run_refresh "start-$name-$mutation" pass render
    if [ "$mutation" = none ]; then
      if refresh_start_matches "$expected" "$reason"; then ok "$name pull request at run start"; else bad "$name pull request at run start" "$OUT"; fi
    else
      if ! refresh_start_matches "$expected" "$reason"; then ok "control: $name $mutation start assertion turns red"; else bad "$name $mutation start control" "$OUT"; fi
      reset_default
      cp "$TMP/start-runner" "$runner"
      commit "$repo"
      git -C "$repo" push -q origin main
    fi
  done
done
unset START_QUERY DISARM_MODE
cp "$TMP/state/push-state.json" "$TMP/state/start-state.json"
reset_default
git --git-dir="$TMP/remote" update-ref refs/heads/kendex/refresh "$push_head"
# One production mutation proves the rolling-PR count assertion observes
# the runner's create decision, rather than merely the fake API's state.
reset_default
python3 - "$runner" <<'PY'
from pathlib import Path
import sys
p = Path(sys.argv[1])
s = p.read_text()
old = 'if [ -z "$pr" ]; then'
assert s.count(old) == 1
p.write_text(s.replace(old, 'if true; then'))
PY
git -C "$repo" add -A
git -C "$repo" commit -qm 'mutate create decision'
git -C "$repo" push -q origin main
creates_before="$(wc -l <"$TMP/state/creates" | tr -d ' ')"
run_refresh stale pass render
if [ "$RC" -eq 0 ] && [ "$(wc -l <"$TMP/state/creates" | tr -d ' ')" -gt "$creates_before" ]; then ok 'control exposes duplicate pull creation'; else bad 'control exposes duplicate pull creation' "$OUT"; fi
# The project selection reads its settings with the release's library, kept
# in a distinct default-branch checkout. tail and sed extract private and TOML
# values. A failure must name its source and stop publication.
reset_default
cp "$TMP/class-runner" "$runner"
commit "$repo"
git -C "$repo" push -q origin main
git -C "$repo" worktree add --detach "$TMP/settings-trusted" HEAD
runner="$TMP/settings-trusted/refresh/refresh-consumer.sh"
release_settings="$TMP/settings-trusted/skills/github-repository-settings/scripts/lib/settings.sh"
cp "$release_settings" "$TMP/boundary-settings"
for command in tail sed; do
  real_command="$(command -v "$command")" || exit 1
  key=KENDEX_REFRESH_PROJECTS
  [ "$command" != sed ] || key=KENDEX_ENV_FILE
  cat >"$TMP/bin/$command" <<SH
#!/usr/bin/env bash
set -euo pipefail
input="\$(cat)" || exit 1
if [[ "\$input" == *$key* ]]; then exit 7; fi
exec "$real_command" "\$@" <<<"\$input"
SH
  chmod +x "$TMP/bin/$command"
  reset_default
  rm -f -- "$repo/.env.local"
  source_path=kendex.settings.toml
  if [ "$command" = sed ]; then
    printf '[env]\nKENDEX_ENV_FILE = ".env.local"\n' >"$repo/kendex.settings.toml"
  else
    printf '[env]\n' >"$repo/kendex.settings.toml"
  fi
  # Ignored, so the private file survives the control's clean checkout.
  grep -qxF .env.local "$repo/.gitignore" 2>/dev/null || printf '.env.local\n' >>"$repo/.gitignore"
  commit "$repo"
  git -C "$repo" push -q origin main
  if [ "$command" = tail ]; then
    source_path="$repo/.env.local"
    printf 'KENDEX_REFRESH_PROJECTS=.\n' >"$source_path"
  fi
  before="$(git --git-dir="$TMP/remote" rev-parse refs/heads/kendex/refresh)" || exit 1
  : >"$TMP/state/calls"
  run_refresh "extract-$command" pass render
  printf -v expected 'review-gate-error=settings-extract value=%q' "${source_path#"$repo/"}"
  if refresh_stopped_at_settings "$before" 'refresh-error=settings-extraction value=KENDEX_REFRESH_PROJECTS' &&
      grep -qxF -- "$expected" <<<"$OUT"; then
    ok "$command extraction failure names its source and stops publication"
  else bad "$command extraction failure" "$OUT"; fi
  # Dropping the class-owned error return must turn both refusal rows red.
  python3 - "$release_settings" <<'PY_EXTRACT'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
a = s.index('rg_settings_extract() {')
b = s.index('\n}', a)
old = s[a:b]
assert old.count('return 2') == 1
changed = s[:a] + old.replace('return 2', 'return 0 # return 2') + s[b:]
assert changed != s
p.write_text(changed)
PY_EXTRACT
  reset_default
  : >"$TMP/state/calls"
  run_refresh "extract-$command-control" pass render
  if [ "$RC" -eq 0 ] && ! grep -qF 'refresh-error=settings-extraction' <<<"$OUT"; then
    ok "control: ignored $command failure publishes"
  else bad "$command extraction failure control" "$OUT"; fi
  cp "$TMP/boundary-settings" "$release_settings"
  rm -f -- "$TMP/bin/$command"
done
rm -f -- "$repo/.env.local"

# The shipped workflow preserves a trusted checkout before refresh replaces
# catalog files. Adoption writes the release tree's caller without executing
# refreshed adoption code.
sandbox
repo="$DIR"
git -C "$repo" branch -M main
printf 'current\n' >"$repo/rendered.txt"
cp "$TMP/stub-change-class" "$repo/.agents/skills/harness-ci/scripts/change-class"
commit "$repo"
git init --bare -q "$TMP/secure-remote"
git --git-dir="$TMP/secure-remote" config gc.auto 0
git --git-dir="$TMP/secure-remote" config maintenance.auto false
git -C "$repo" remote add origin "$TMP/secure-remote"
git -C "$repo" push -q origin main
git -C "$repo" worktree add --detach "$TMP/trusted" HEAD
runner="$TMP/trusted/refresh/refresh-consumer.sh"
: >"$TMP/state/pr"
: >"$TMP/state/creates"
HOSTILE=1
run_refresh refreshed pass render
if [ "$RC" -eq 0 ] && [ ! -e "$TMP/state/hostile" ] &&
    [ "$(wc -l <"$TMP/state/creates" | tr -d ' ')" -eq 1 ] &&
    cmp -s "$repo/.github/workflows/kendex-refresh.yml" "$CALLER" &&
    jq -e '[.[] | objects | .path] == []' "$repo/.kendex-generated.json" >/dev/null; then
  ok 'automatic adoption writes the caller and opens the pull request without executing refreshed code'
else bad 'automatic adoption boundary' "$OUT"; fi
# A committed hand edit refuses before adoption and every publication.
reset_default
mkdir -p "$repo/.github/workflows"
cp "$CALLER" "$repo/.github/workflows/kendex-refresh.yml"
file_edit "$repo" .github/workflows/kendex-refresh.yml 1 '^name: ' 's/^name: .*/name: consumer edit/'
commit "$repo"
git -C "$repo" push -q origin main
cp "$repo/.github/workflows/kendex-refresh.yml" "$TMP/workflow-before"
cp "$repo/.kendex-generated.json" "$TMP/inventory-before"
before="$(git --git-dir="$TMP/secure-remote" rev-parse refs/heads/kendex/refresh)"
: >"$TMP/state/calls"
run_refresh refreshed pass render
if [ "$RC" -eq 1 ] && grep -qxF "refresh-error=workflow-edited value=$repo/.github/workflows/kendex-refresh.yml" <<<"$OUT" &&
    cmp -s "$TMP/workflow-before" "$repo/.github/workflows/kendex-refresh.yml" &&
    cmp -s "$TMP/inventory-before" "$repo/.kendex-generated.json" &&
    [ "$before" = "$(git --git-dir="$TMP/secure-remote" rev-parse refs/heads/kendex/refresh)" ] &&
    ! grep -qE '^api --method (POST|PATCH)|^pr merge ' "$TMP/state/calls"; then
  ok 'workflow hand edit preserves files and stops publication'
else bad 'workflow hand edit preservation' "$OUT"; fi
# Restoring execution from the refreshed checkout must reach the hostile
# script before verification, even when that script retains the expected name.
python3 - "$runner" <<'TRUST_CONTROL'
from pathlib import Path
import sys
p=Path(sys.argv[1]); s=p.read_text(); needle='"$SCRIPT_DIR/adopt-refresh.sh" --templates-dir "$templates"'
assert s.count(needle)==1
replacement='refresh/adopt-refresh.sh --templates-dir "$templates" # '+needle
p.write_text(s.replace(needle,replacement))
TRUST_CONTROL
reset_default
run_refresh refreshed pass render
if [ "$RC" -eq 89 ] && [ -s "$TMP/state/hostile" ]; then
  ok 'control: refreshed adoption code executes when the trusted path is removed'
else bad 'trusted adoption control' "$OUT"; fi
unset HOSTILE
# A refresh that changes github-repository-settings carries its render. The
# default branch holds a render made with an older copy whose spec had one
# more default surface; the refreshed copy no longer produces that file. The
# fresh checkout has no arming record, and the run asks kendex to render once
# with no credential. The stub kendex stands in for the CLI's verb: it runs
# the installed package's render, or says the package is absent.
sandbox
repo="$DIR"
git -C "$repo" branch -M main
printf '[]\n' >"$repo/.kendex-generated.json"
printf 'current\n' >"$repo/rendered.txt"
printf '# fixture\n\n## Code Review Rules\n\n' >"$repo/AGENTS.md"
bot_table='[bot-instructions]
schema = 1

[bot-instructions.repo]
name = "fixture"
summary = "A fixture repository."

[bot-instructions.bots]
codex = true
copilot = true
'
printf 'schema = 7\n\n%s' "$bot_table" >"$repo/kendex.toml"
cp "$TMP/stub-change-class" "$repo/.agents/skills/harness-ci/scripts/change-class"
cp -R "$SKILLS_DIR/github-repository-settings" "$TMP/bot-release"
rm -rf -- "${TMP:?}/bot-release/tests"
cp -R "$TMP/bot-release" "$repo/.agents/skills/github-repository-settings"
printf '[env]\nGITHUB_STANDARD_BOT_REVIEW = "on"\n' >"$repo/kendex.settings.toml"
python3 - "$repo/.agents/skills/github-repository-settings/SKILL.md" <<'OLD_SPEC'
from pathlib import Path
import sys
p = Path(sys.argv[1])
s = p.read_text()
# The last fence closes the default surfaces block, the section the file ends on.
head, fence, tail = s.rpartition('"""\n```\n')
assert fence and not tail.strip(), "the default surfaces block changed shape"
retired = '\n[[surface]]\nname = "docs-plans"\nglobs = ["docs/plans/**"]\nreviewer_only = true\ninstructions = """\nA file here is a plan.\n'
p.write_text(head + '"""\n' + retired + fence + tail)
OLD_SPEC
(cd "$repo" && git add -A && .agents/skills/github-repository-settings/scripts/bot-instructions adopt >/dev/null &&
  .agents/skills/github-repository-settings/scripts/github-repository-settings setup-install >/dev/null) || exit 1
[ -f "$repo/.github/instructions/docs-plans.instructions.md" ] || exit 1
commit "$repo"
git init --bare -q "$TMP/bot-remote"
git --git-dir="$TMP/bot-remote" config gc.auto 0
git --git-dir="$TMP/bot-remote" config maintenance.auto false
git -C "$repo" remote add origin "$TMP/bot-remote"
git -C "$repo" push -q origin main
LEASE_REMOTE="$TMP/bot-remote"
git -C "$repo" worktree add --detach "$TMP/bot-trusted" HEAD
runner="$TMP/bot-trusted/refresh/refresh-consumer.sh"
cp "$runner" "$TMP/bot-runner"
: >"$TMP/state/pr"
: >"$TMP/state/creates"
REFRESH_BOT="$TMP/bot-release"
# Each control is one edit to the trusted runner copy, which the row puts back.
bot_runner_edit() { # OLD NEW
  python3 - "$runner" "$1" "$2" <<'EDIT'
from pathlib import Path
import sys
p, old, new = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
s = p.read_text()
assert s.count(old) == 1, old
p.write_text(s.replace(old, new))
EDIT
}
# The bot-instructions check the consumer runs, over the tree the run pushed.
pushed_check() {
  local head
  if [ "$RC" -ne 0 ] || ! grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT"; then
    printf '%s\n' "$OUT" >&2
    return 2
  fi
  if ! head="$(git --git-dir="$LEASE_REMOTE" rev-parse refs/heads/kendex/refresh)"; then
    printf '%s\n' "$OUT" >&2
    return 2
  fi
  git -C "$repo" worktree add -q --detach "$TMP/bot-pushed" "$head" || return 2
  check_rc=0
  check_out="$("$TMP/bot-pushed/.agents/skills/github-repository-settings/scripts/github-repository-settings" check --repo "$TMP/bot-pushed" 2>&1)" || check_rc=$?
  pushed_plans=no
  [ ! -e "$TMP/bot-pushed/.github/instructions/docs-plans.instructions.md" ] || pushed_plans=yes
  git -C "$repo" worktree remove --force "$TMP/bot-pushed"
}
render_call='render_output="$(env -i PATH="$PATH" HOME="$HOME" KENDEX_UI=plain kendex bot-instructions-render 2>&1)"'
# A runner that never renders is the control: the package ships alone, and
# the check the consumer requires reds on the pushed tree.
for mutation in none unrendered; do
  reset_default
  [ "$mutation" = none ] || bot_runner_edit "$render_call" 'render_output=""'
  run_refresh "bot-render-$mutation" pass render
  pushed_check
  rendered=no
  if [ "$RC" -eq 0 ] && grep -qxF 'removed .github/instructions/docs-plans.instructions.md' <<<"$OUT" &&
      [ "$check_rc" -eq 0 ] && [ "$pushed_plans" = no ] &&
      [ ! -e "$(git -C "$repo" rev-parse --absolute-git-dir)/kendex/armed" ]; then rendered=yes; fi
  case "$mutation:$rendered" in
    none:yes) ok 'a refreshed github-repository-settings package ships with its render, with no arming record' ;;
    unrendered:no)
      if [ "$check_rc" -eq 1 ] && [ "$pushed_plans" = yes ] &&
          grep -qE '^orphan: .+ \[\.github/instructions/docs-plans\.instructions\.md\]$' <<<"$check_out"; then
        ok 'control: a refresh that skips the render publishes an orphaned review file'
      else
        bad 'unrendered publication must report the retired surface as an orphan' "$check_out"
      fi ;;
    *) bad "refreshed bot-instructions render mutation=$mutation" "$OUT"$'\n'"$check_out" ;;
  esac
  cp "$TMP/bot-runner" "$runner"
done
# The render sees none of the run's credentials. A runner that keeps its
# environment is the control.
for mutation in none inherited; do
  reset_default
  rm -f -- "${TMP:?}/state/render-env"
  [ "$mutation" = none ] || bot_runner_edit 'env -i PATH="$PATH" HOME="$HOME" KENDEX_UI=plain kendex bot-instructions-render' 'kendex bot-instructions-render'
  run_refresh bot-isolated pass render
  isolated=no
  if [ "$RC" -eq 0 ] && [ -s "$TMP/state/render-env" ] &&
      ! grep -qE 'test-token|private-test-value' "$TMP/state/render-env"; then isolated=yes; fi
  case "$mutation:$isolated" in
    none:yes) ok 'the refresh render runs with no credential in its environment' ;;
    inherited:no) ok 'control: a render that inherits the run environment sees its credentials' ;;
    *) bad "credential-free render mutation=$mutation" "$OUT" ;;
  esac
  cp "$TMP/bot-runner" "$runner"
done
# A refresh that adds the first file under a new harness subtree renders the
# exclusions for the tree the pull request carries, because the refresh is
# staged before the render reads the index. Rendering before staging is the
# control: the exclusions miss the new subtree and the check reds on drift.
reset_default
mkdir -p "$repo/.claude/agents"
printf 'x\n' >"$repo/.claude/agents/a.md"
printf 'schema = 7\n\n[install]\nharnesses = ["claude"]\n\n%s\n[bot-instructions.exclusions]\nderive_render = true\n' "$bot_table" >"$repo/kendex.toml"
(cd "$repo" && git add -A && .agents/skills/github-repository-settings/scripts/github-repository-settings setup-install >/dev/null) || exit 1
commit "$repo"
git -C "$repo" push -q origin main
REFRESH_ADDS=.claude/commands/c.md
stage_first=$'git add -A\nrender_status=0'
for mutation in none unstaged; do
  reset_default
  [ "$mutation" = none ] || bot_runner_edit "$stage_first" 'render_status=0'
  run_refresh bot-subtree pass render
  pushed_check
  staged=no
  if [ "$RC" -eq 0 ] && [ "$check_rc" -eq 0 ]; then staged=yes; fi
  case "$mutation:$staged" in
    none:yes) ok 'a refresh that adds a harness subtree pushes exclusions the check accepts' ;;
    unstaged:no)
      if [ "$check_rc" -eq 1 ] &&
          grep -qE '^drift: differs from a fresh render, first at line [0-9]+ \[\.github/instructions/code-review\.md\]$' <<<"$check_out"; then
        ok 'control: a render before staging publishes stale review exclusions'
      else
        bad 'unstaged publication must report drift in the review exclusion guide' "$check_out"
      fi ;;
    *) bad "new harness subtree mutation=$mutation" "$OUT"$'\n'"$check_out" ;;
  esac
  cp "$TMP/bot-runner" "$runner"
done
unset REFRESH_ADDS
# Each render result is exercised with the actual render call and its refusal.
bot_arm() { # NAME RENDER_EXIT RENDER_SAID RC LINE PUBLISHED OLD NEW
  local mutation published held
  local mutations=(none)
  [ -z "${7:-}" ] || mutations+=("$1")
  for mutation in "${mutations[@]}"; do
    reset_default
    printf '%s\n' "$2" >"$TMP/state/render-exit"
    printf '%s\n' "$3" >"$TMP/state/render-said"
    [ "$mutation" = none ] || bot_runner_edit "$7" "$8"
    run_refresh "bot-arm-$1" pass render
    published=no
    ! grep -q '^refresh-state=' <<<"$OUT" || published=yes
    held=no
    if [ "$RC" -eq "$4" ] && grep -qxF -- "$5" <<<"$OUT" && [ "$published" = "$6" ]; then held=yes; fi
    case "$mutation:$held" in
      none:yes) ok "bot-instructions $1: exit $4 with $5" ;;
      "$1":no) ok "control: bot-instructions $1 breaks without its runner line" ;;
      *) bad "bot-instructions $1 mutation=$mutation" "$OUT" ;;
    esac
    cp "$TMP/bot-runner" "$runner"
  done
}
skip_line='refresh-render=skipped package=bot-instructions cause='
bot_arm absent 0 'bot-instructions-render=absent' 0 "${skip_line}absent" yes \
  "  if [ \"\$render_status\" -eq 0 ] && grep -qxF 'bot-instructions-render=absent' <<<\"\$render_output\"; then render_skip=absent; fi" \
  '  :'
bot_arm render-error 1 'bot-instructions: findings=1' 1 'refresh-error=bot-instructions-render value=1' no \
  $'"${render_failure:+ cause=$render_failure}" >&2\n  exit 1\n' $'"${render_failure:+ cause=$render_failure}" >&2\n'
bot_arm refused 2 'bot-instructions: findings=1' 1 'refresh-error=bot-instructions-render value=2' no \
  "grep -qx 'bot-instructions: unconfigured=.*'" 'true'
# A copy installed before the render reported an unconfigured repository with
# exit 0 refuses it with exit 2, and the run still leaves that consumer alone.
legacy_status=0
legacy_record="$("$BASH" "$REVIEW_PREDECESSOR/scripts/bot-instructions" render 2>&1)" || legacy_status=$?
bot_arm unconfigured-earlier "$legacy_status" "$legacy_record" 0 "${skip_line}unconfigured" yes \
  "    0|2) if grep -qx 'bot-instructions: unconfigured=.*' <<<\"\$render_output\"; then render_skip=unconfigured; fi ;;"$'\n' ''
successor_record=$'github-repository-settings: unconfigured=kendex.toml\ngithub-repository-settings: renders=none'
bot_arm canonical-only 0 "$successor_record" 0 "${skip_line}unconfigured" yes
bot_arm appended-successor 0 "$legacy_record"$'\n'"$successor_record" 0 "${skip_line}unconfigured" yes
bot_arm appended-refusal 2 "$legacy_record"$'\n'"$successor_record" 1 'refresh-error=bot-instructions-render value=2' no
bot_arm appended-incomplete 0 "$legacy_record"$'\n'"${successor_record%%$'\n'*}" 1 \
  'refresh-error=bot-instructions-render value=0 cause=malformed-attestation' no
rm -f -- "${TMP:?}/state/render-exit" "${TMP:?}/state/render-said"
# A consumer that installed the package and never configured it is not set
# up by a refresh: the package reports it unconfigured, nothing renders, and
# the run says why. The released reader still needs the old pair.
reset_default
git -C "$repo" rm -q -r -- .github AGENTS.md
printf 'schema = 7\n' >"$repo/kendex.toml"
commit "$repo"
git -C "$repo" push -q origin main
historical_refresh_files bf6b7cc0f39c741452315bfc2896d25057fd5500 "$TMP/older-review-refresh" refresh/refresh-consumer.sh
for reader in current older; do
  reset_default
  if [ "$reader" = older ]; then cp "$TMP/older-review-refresh/refresh/refresh-consumer.sh" "$runner"; fi
  run_refresh "bot-unconfigured-$reader" pass render
  if [ "$RC" -eq 0 ] && grep -qxF 'refresh-render=skipped package=bot-instructions cause=unconfigured' <<<"$OUT" &&
      grep -qxF 'github-repository-settings: renders=none' <<<"$OUT" &&
      [ ! -e "$repo/.github/copilot-instructions.md" ]; then
    ok "$reader hosted reader skips a clean unconfigured successor"
  else bad "unconfigured successor reader=$reader" "$OUT"; fi
  cp "$TMP/bot-runner" "$runner"
done
reset_default
git -C "$repo" rm -q -- kendex.settings.toml
printf 'schema = 7\n\n[skills.review-gate]\n' >"$repo/kendex.toml"
commit "$repo"
git -C "$repo" push -q origin main
run_refresh bot-unconfigured-dependency pass render
if [ "$RC" -eq 0 ] && grep -qxF 'refresh-state=pushed pr=1 class=render' <<<"$OUT" &&
    grep -qxF 'refresh-render=skipped package=bot-instructions cause=unconfigured' <<<"$OUT" &&
    [ ! -e "$repo/.github/copilot-instructions.md" ]; then
  ok 'an unconfigured consumer that takes review settings as a dependency publishes with the render skipped'
else bad 'unconfigured review settings dependency' "$OUT"; fi
unset REFRESH_BOT LEASE_REMOTE
# The CLI producer succeeds on a hold. The runner must read its ledger,
# preserve a fully classified edit set before adoption or publication.
if [ -z "$REAL_KENDEX" ]; then
  printf '  SKIP: real held-render consumer rows need kendex on PATH\n'
else
  cat >"$TMP/bin/kendex" <<'REAL_KENDEX_SH'
#!/usr/bin/env bash
set -euo pipefail
# The render call clears test variables, so its executable path is fixture data.
if [ "$1" = bot-instructions-render ]; then exec "@REAL_KENDEX@" "$@"; fi
printf '%s\n' "$*" >>"$TEST_STATE/kendex"
if [ "$TEST_KENDEX_OUTPUT" = legacy-schema ] &&
    { [ "$1" = refresh ] || { [ "$1" = apply ] && [ "${2:-}" = --plan ]; }; }; then
  # The legacy CLI refusal is fixture data; the runner still owns its rewrite.
  python3 - "$TEST_STATE/legacy-schema.json" <<'LEGACY_SCHEMA'
from pathlib import Path
import json
import sys
fixture = json.loads(Path(sys.argv[1]).read_text())
path = Path(fixture["path"])
old, current = fixture["old"], fixture["current"]
# This table's producer puts the root schema on its first line.
if path.read_bytes().split(b"\n", 1)[0] == f"schema = {old}".encode():
    print(f"Error: {path}: this manifest could not be read \u2014 it is a schema {old} manifest, and this kendex writes schema {current}", file=sys.stderr)
    raise SystemExit(1)
LEGACY_SCHEMA
fi
if [ "$TEST_KENDEX_OUTPUT" = failed ] && [ "$1" = refresh ]; then
  printf 'catalog read failed\n' >&2
  exit 17
fi
if [ "$TEST_KENDEX_OUTPUT" = truncated ] && [ "$1" = refresh ]; then
  # A lost held-item record must never permit adoption or publication.
  "$TEST_REAL_KENDEX" "$@" 2>&1 | sed '/^  .*: edited on disk since install /d'
else
  exec "$TEST_REAL_KENDEX" "$@"
fi
REAL_KENDEX_SH
  file_edit "$TMP/bin" kendex 1 '@REAL_KENDEX@' "s|@REAL_KENDEX@|$REAL_KENDEX|"
  REAL_MANIFEST_SCHEMA="$(real_manifest_schema)"
  for mode in on off dependency migrated; do
    real_refresh_fixture "review-mode-$mode"
    file_edit "$repo" .agents/skills/probe/SKILL.md 1 '^Hand edit\.$' '/^Hand edit\.$/d'
    # The generic sandbox vendors review-gate by hand. This fixture lets the
    # real CLI install the dependency from its own catalog.
    rm -rf -- "${repo:?}/.agents/skills/review-gate"
    review_catalog="$real_root/git/owner/catalog"
    cp -R "$SKILLS_DIR/github-repository-settings" "$review_catalog/skills/github-repository-settings"
    if [ "$mode" != dependency ]; then
      legacy="$review_catalog/skills/bot-instructions"
      cp -R "$REVIEW_PREDECESSOR" "$legacy"
      cp -R "$SKILLS_DIR/github-repository-settings/scripts/lib" "$legacy/scripts/lib"
      cp "$SKILLS_DIR/github-repository-settings/scripts/bot-instructions" "$legacy/scripts/bot-instructions"
      cp "$SKILLS_DIR/github-repository-settings/schemas/repo-toml.md" "$legacy/schemas/repo-toml.md"
      chmod +x "$legacy/scripts/bot-instructions"
    fi
    for package in reviewer review-gate; do
      mkdir -p "$review_catalog/skills/$package"
      printf '%s\n' '---' "name: $package" 'description: fixture dependency' '---' >"$review_catalog/skills/$package/SKILL.md"
    done
    file_edit "$review_catalog" skills/github-repository-settings/SKILL.md 1 '^### rounds$' \
      's/^### rounds$/### rounds\n\nSuccessor fixture doctrine./'
    printf '\n%s\n' "$bot_table" >>"$repo/kendex.toml"
    if [ "$mode" != dependency ]; then
      printf '[skills.bot-instructions]\nsource = "cat"\n' >>"$repo/kendex.toml"
    fi
    if [ "$mode" = dependency ]; then
      file_edit "$review_catalog" skills/probe/SKILL.md 1 '^description: fixture skill$' \
        's/^description: fixture skill$/description: fixture skill\ndependencies:\n  required: [github-repository-settings]/'
      printf '[env]\nGITHUB_STANDARD_BOT_REVIEW = "on"\n' >"$repo/kendex.settings.toml"
    elif [ "$mode" = migrated ]; then
      file_edit "$review_catalog" skills/probe/SKILL.md 1 '^description: fixture skill$' \
        's/^description: fixture skill$/description: fixture skill\ndependencies:\n  required: [github-repository-settings, bot-instructions]/'
      : >"$repo/kendex.settings.toml"
    else
      printf '[skills.github-repository-settings]\nsource = "cat"\n' >>"$repo/kendex.toml"
      printf '[env]\nGITHUB_STANDARD_BOT_REVIEW = "%s"\n' "$mode" >"$repo/kendex.settings.toml"
    fi
    commit "$review_catalog"
    printf '# fixture\n\n## Code Review Rules\n\n' >"$repo/AGENTS.md"
    (cd -- "$repo" && env -i PATH="$PATH" HOME="$real_root/home" KENDEX_REAL_HOME=1 \
      GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
      KENDEX_GIT_BASE="file://$real_root/git" KENDEX_UI=plain "$REAL_KENDEX" refresh --scope project --yes --leave) || exit 1
    seed="$repo/.agents/skills/bot-instructions/scripts/bot-instructions"
    if [ "$mode" = dependency ]; then
      seed="$repo/.agents/skills/github-repository-settings/scripts/bot-instructions"
      if [ -e "$repo/.agents/skills/bot-instructions" ] || [ ! -x "$seed" ]; then
        bad 'a dependency-only successor installs without a predecessor' ''
        continue
      fi
    fi
    adopt_status=0
    "$seed" adopt --repo "$repo" >"$real_root/adopt-review" 2>&1 || adopt_status=$?
    [ "$adopt_status" -le 1 ] || { cat "$real_root/adopt-review" >&2; exit 1; }
    "$seed" render --repo "$repo" >"$real_root/seed-review" 2>&1 || { cat "$real_root/seed-review" >&2; exit 1; }
    cp "$repo/.github/instructions/code-review.md" "$real_root/before-doctrine"
    # A changed summary forces a refresh even when the legacy mode remains.
    file_edit "$repo" kendex.toml 1 '^summary = "A fixture repository\."' \
      's/A fixture repository\./Current fixture summary./'
    if [ "$mode" = migrated ]; then
      # Ordinary refresh preserves a still-declared retired owner and prints
      # the migration advice from its catalog before the consumer removes it.
      migration='Declare github-repository-settings and set GITHUB_STANDARD_BOT_REVIEW to on or off in kendex.settings.toml.'
      printf 'is_source_catalog = true\n[retired.skills]\nbot-instructions = "%s"\n' "$migration" >"$review_catalog/kendex.toml"
      git -C "$review_catalog" rm -qr -- skills/bot-instructions
      commit "$review_catalog"
      kept_status=0
      kept="$(cd -- "$repo" && env -i PATH="$PATH" HOME="$real_root/home" KENDEX_REAL_HOME=1 \
        GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
        KENDEX_GIT_BASE="file://$real_root/git" KENDEX_UI=plain "$REAL_KENDEX" refresh --scope project --yes --leave 2>&1)" || kept_status=$?
      if [ "$kept_status" -eq 0 ] && [ -x "$seed" ] &&
        [[ "$kept" == *'bot-instructions: retired by cat; kept;'*"$migration"* ]]; then
        ok 'ordinary refresh keeps the declared retired predecessor and reports its migration'
      else
        bad 'ordinary refresh keeps the declared retired predecessor and reports its migration' "$kept"
        continue
      fi
      file_edit "$repo" kendex.toml 1 '^\[skills.bot-instructions\]$' '/^\[skills.bot-instructions\]$/{N;d;}'
      printf '[env]\nGITHUB_STANDARD_BOT_REVIEW = "on"\n' >"$repo/kendex.settings.toml"
      commit "$repo"
      git -C "$repo" cat-file -e HEAD:.agents/skills/bot-instructions/SKILL.md
      file_edit "$review_catalog" skills/probe/SKILL.md 1 'github-repository-settings, bot-instructions' \
        's/github-repository-settings, bot-instructions/github-repository-settings/'
      commit "$review_catalog"
    fi
    publish_real_fixture
    run_real_refresh
    review_ref=refs/heads/kendex/refresh
    if [ "$RC" -eq 0 ] && [ -s "$TMP/state/creates" ] &&
      [ ! -e "$repo/.git/kendex/armed/bot-instructions/-record" ] &&
      [ ! -e "$repo/.git/kendex/armed/github-repository-settings/-record" ] &&
      git --git-dir="$real_root/remote" show "$review_ref:AGENTS.md" >"$real_root/review-agents" &&
      git --git-dir="$real_root/remote" show "$review_ref:.github/instructions/code-review.md" >"$real_root/review-doctrine"; then
      case "$mode" in
        on) if grep -qF 'Successor fixture doctrine.' "$real_root/review-doctrine" &&
              grep -qF '.github/instructions/code-review.md' "$real_root/review-agents"; then
              ok 'one-run refresh with both packages installs successor full output without arming'; continue
            fi ;;
        off) if cmp -s "$real_root/before-doctrine" "$real_root/review-doctrine" &&
               grep -qF 'github-repository-settings/SKILL.md#doctrine' "$real_root/review-agents"; then
               ok 'one-run refresh with both packages updates the successor local region without arming'; continue
             fi ;;
        dependency)
          candidate="$real_root/pushed-review"
          if head="$(git --git-dir="$real_root/remote" rev-parse "$review_ref")" &&
              git -C "$repo" worktree add -q --detach "$candidate" "$head" &&
              check_out="$("$candidate/.agents/skills/github-repository-settings/scripts/github-repository-settings" \
                check --repo "$candidate" --staged --json)" &&
              jq -e '.version == 1 and (.paths | contains([".github/copilot-instructions.md", ".github/instructions/code-review.md"]))' \
                <<<"$check_out" >/dev/null &&
              grep -qF 'Current fixture summary.' "$candidate/.github/copilot-instructions.md" &&
              grep -qF 'Successor fixture doctrine.' "$real_root/review-doctrine"; then
            ok 'one-run refresh checks whole review files with a dependency-only successor'
            continue
          fi ;;
        migrated) if ! git --git-dir="$real_root/remote" cat-file -e "$review_ref:.agents/skills/bot-instructions/SKILL.md" 2>/dev/null &&
                    grep -qF 'Successor fixture doctrine.' "$real_root/review-doctrine" &&
                    grep -qF '.github/instructions/code-review.md' "$real_root/review-agents"; then
                    ok 'one-run refresh uses the committed full mode after the standalone dependency leaves'; continue
                  fi ;;
      esac
    fi
    bad "one-run review render mode=$mode" "$OUT"
  done
  # Live rows test engine migration. Legacy refusal rows reach the shell fallback
  # with the same byte assertion for its passing baselines and runner controls.
  for row in previous older unsupported newer missing current source-catalog legacy-previous legacy-source-catalog step-control distance-control table-control manifest-control; do
    manifest=kendex.toml
    case "$row" in source-catalog | legacy-source-catalog | manifest-control) manifest=kendex-local.toml ;; esac
    real_refresh_fixture "schema-$row" "$manifest"
    file_edit "$repo" .agents/skills/probe/SKILL.md 1 '^Hand edit\.$' '/^Hand edit\.$/d'
    printf 'New upstream content.\n' >>"$real_root/git/owner/catalog/skills/probe/SKILL.md"
    commit "$real_root/git/owner/catalog"
    committed="$REAL_MANIFEST_SCHEMA"
    case "$row" in
      previous | source-catalog | legacy-previous | legacy-source-catalog | step-control | table-control | manifest-control) committed=$((REAL_MANIFEST_SCHEMA - 1)) ;;
      # Schema 6 has an engine migration chain; schema 5 has none and reaches
      # the shell fallback's refusal, including its distance control.
      older) committed=6 ;;
      unsupported | distance-control) committed=5 ;;
      newer) committed=$((REAL_MANIFEST_SCHEMA + 1)) ;;
    esac
    python3 - "$repo/$manifest" "$committed" "$row" "$bot_table" <<'SCHEMA_FIXTURE'
from pathlib import Path
import sys
path = Path(sys.argv[1]).resolve()
data = path.read_bytes()
_, rest = data.split(b"\n", 1)
schema = b"" if sys.argv[3] == "missing" else f"schema = {sys.argv[2]}\n".encode()
path.write_bytes(schema + rest + b"\n" + sys.argv[4].encode())
SCHEMA_FIXTURE
    KENDEX_OUTPUT=normal
    case "$row" in
      legacy-previous | legacy-source-catalog | step-control | table-control | manifest-control)
        KENDEX_OUTPUT=legacy-schema
        python3 - "$TMP/state/legacy-schema.json" "$repo/$manifest" "$committed" "$REAL_MANIFEST_SCHEMA" <<'LEGACY_FIXTURE'
from pathlib import Path
import json
import sys
Path(sys.argv[1]).write_text(json.dumps({
    "path": str(Path(sys.argv[2]).resolve()),
    "old": int(sys.argv[3]),
    "current": int(sys.argv[4]),
}))
LEGACY_FIXTURE
        ;;
    esac
    runner="$repo/refresh/refresh-consumer.sh"
    cp "$runner" "$real_root/schema-runner"
    if [[ "$row" == *-control ]]; then
      python3 - "$runner" "$row" <<'SCHEMA_CONTROL'
from pathlib import Path
import sys
path = Path(sys.argv[1]).resolve()
text = path.read_text()
if sys.argv[2] == "step-control":
    old = 'if [[ "$schema_probe" =~ $schema_pattern ]]; then'
    new = 'if false && [[ "$schema_probe" =~ $schema_pattern ]]; then'
elif sys.argv[2] == "distance-control":
    old, new = "and previous + 1 == current:", "and previous < current:"
elif sys.argv[2] == "manifest-control":
    old, new = "path = Path(sys.argv[3]).resolve()", 'path = Path("kendex.toml").resolve()'
else:
    old = '''    candidates = []
    for index, line in enumerate(lines):
        content = line.rstrip(b"\\r\\n")
        if content.lstrip().startswith(b"["):
            break
        if content == f"schema = {previous}".encode():
            candidates.append(index)
    if len(candidates) == 1:
        index = candidates[0]
        lines[index] = lines[index].replace(f"schema = {previous}".encode(), f"schema = {current}".encode(), 1)
        path.write_bytes(b"".join(lines))'''
    new = '''    for index, line in enumerate(lines):
        content = line.rstrip(b"\\r\\n")
        if content.startswith(b"schema = "):
            lines[index] = f"schema = {current}".encode() + line[len(content):]
    path.write_bytes(b"".join(lines))'''
assert text.count(old) == 1
changed = text.replace(old, new)
assert changed != text
path.write_text(changed)
SCHEMA_CONTROL
    fi
    publish_real_fixture
    git -C "$repo" show "main:$manifest" >"$real_root/schema-before"
    if [ "$manifest" = kendex-local.toml ]; then
      git -C "$repo" show main:kendex.toml >"$real_root/catalog-before"
    fi
    run_real_refresh
    schema_passed=no
    case "$row" in
      unsupported | newer | missing | distance-control)
        if real_refresh_stopped 'refresh-error=refresh value=' &&
            cmp -s "$real_root/schema-before" "$repo/$manifest"; then schema_passed=yes; fi ;;
      previous | older | current | source-catalog | legacy-previous | legacy-source-catalog | step-control | table-control | manifest-control)
        if [ "$RC" -eq 0 ] && [ -s "$TMP/state/creates" ]; then
          git --git-dir="$real_root/remote" show "refs/heads/kendex/refresh:$manifest" >"$real_root/schema-after"
          if python3 - "$real_root/schema-before" "$real_root/schema-after" "$committed" "$REAL_MANIFEST_SCHEMA" <<'SCHEMA_ASSERT'
from pathlib import Path
import sys
before, after = (Path(p).read_bytes() for p in sys.argv[1:3])
old, current = sys.argv[3:]
assert after == before.replace(f"schema = {old}\n".encode(), f"schema = {current}\n".encode(), 1)
SCHEMA_ASSERT
          then
            paths="$(git --git-dir="$real_root/remote" diff --name-only main refs/heads/kendex/refresh -- "$manifest")"
            if { [ "$row" != current ] && [ "$paths" = "$manifest" ]; } ||
                { [ "$row" = current ] && [ -z "$paths" ]; }; then schema_passed=yes; fi
            if [ "$manifest" = kendex-local.toml ]; then
              git --git-dir="$real_root/remote" show refs/heads/kendex/refresh:kendex.toml >"$real_root/catalog-after"
              cmp -s "$real_root/catalog-before" "$real_root/catalog-after" || schema_passed=no
            fi
          fi
        fi ;;
    esac
    cp "$real_root/schema-runner" "$runner"
    case "$row:$schema_passed" in
      step-control:no)
        if real_refresh_stopped 'refresh-error=refresh value='; then
          ok 'control: no schema edit leaves the real refresh refused'
        else bad "$row schema control" "$OUT"; fi ;;
      manifest-control:no)
        if real_refresh_stopped 'refresh-error=refresh value=' &&
            cmp -s "$real_root/schema-before" "$repo/$manifest" &&
            cmp -s "$real_root/catalog-before" "$repo/kendex.toml"; then
          ok 'control: a hard-coded manifest leaves the source-catalog refresh refused'
        else bad "$row schema control" "$OUT"; fi ;;
      distance-control:no)
        if ! cmp -s "$real_root/schema-before" "$repo/$manifest" &&
            grep -qxF "schema = $REAL_MANIFEST_SCHEMA" "$repo/$manifest"; then
          ok 'control: a wider schema distance changes the refused manifest'
        else bad "$row schema control" "$OUT"; fi ;;
      table-control:no)
        if python3 - "$real_root/schema-before" "$repo/$manifest" "$committed" "$REAL_MANIFEST_SCHEMA" <<'TABLE_CONTROL_ASSERT'
from pathlib import Path
import sys
before, after = (Path(p).read_bytes() for p in sys.argv[1:3])
old, current = sys.argv[3:]
expected = before.replace(f"schema = {old}\n".encode(), f"schema = {current}\n".encode(), 1)
assert after == expected.replace(b"schema = 1\n", f"schema = {current}\n".encode(), 1)
TABLE_CONTROL_ASSERT
        then ok 'control: an unbounded rewrite also changes the bot-instructions schema'
        else bad "$row schema control" "$OUT"; fi ;;
      *-control:yes) bad "$row schema control" "$OUT" ;;
      legacy-*:yes) ok "$row legacy refusal contract preserves every other manifest byte" ;;
      *:yes) ok "$row real schema refresh preserves every other manifest byte" ;;
      *) bad "$row real schema refresh" "$OUT" ;;
    esac
  done
  unset KENDEX_OUTPUT
  for row in local upstream shared multiple discard-control baseline; do
    real_refresh_fixture "$row"
    expected_edits='.agents/skills/probe/SKILL.md'
    expected_holds='skill probe for Claude Code: edited on disk since install — keep it as a fork, or apply with edits discarded'
    if [ "$row" = upstream ]; then
      printf 'New upstream content.\n' >>"$real_root/git/owner/catalog/skills/probe/SKILL.md"
      commit "$real_root/git/owner/catalog"
      expected_holds='skill probe for Claude Code: edited on disk and changed upstream — keep your edits as a fork, or apply with edits discarded'
    elif [ "$row" = shared ]; then
      file_edit "$repo" kendex.toml 1 '^harnesses = \["claude"\]$' \
        's/harnesses = \["claude"\]/harnesses = ["claude", "pi"]/'
      expected_holds="$expected_holds
skill probe for Pi: its files were edited on disk after another tool installed them — keep the edits as a fork, or apply with edits discarded"
    elif [ "$row" != local ]; then
      mkdir -p "$real_root/git/owner/catalog/skills/second"
      cp "$real_root/git/owner/catalog/skills/probe/SKILL.md" "$real_root/git/owner/catalog/skills/second/SKILL.md"
      file_edit "$real_root/git/owner/catalog" skills/second/SKILL.md 1 '^name: probe$' 's/^name: probe$/name: second/'
      commit "$real_root/git/owner/catalog"
      printf '\n[skills.second]\nsource = "cat"\n' >>"$repo/kendex.toml"
      (cd -- "$repo" && env -i PATH="$PATH" HOME="$real_root/home" KENDEX_REAL_HOME=1 \
        GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
        KENDEX_GIT_BASE="file://$real_root/git" KENDEX_UI=plain "$REAL_KENDEX" refresh --scope project --yes --leave)
      printf 'Hand edit.\n' >>"$repo/.agents/skills/second/SKILL.md"
      expected_holds="$expected_holds
skill second for Claude Code: edited on disk since install — keep it as a fork, or apply with edits discarded"
      expected_edits="$expected_edits
.agents/skills/second/SKILL.md"
    fi
    publish_real_fixture
    mkdir -p "$real_root/before"
    while IFS= read -r edited; do
      mkdir -p "$real_root/before/${edited%/*}"
      cp "$repo/$edited" "$real_root/before/$edited"
    done <<<"$expected_edits"
    if [ "$row" = discard-control ]; then
      python3 - "$runner" <<'DISCARD_CONTROL'
from pathlib import Path
import sys
p=Path(sys.argv[1]).resolve(); s=p.read_text()
old='  exit 1\nfi\n# refresh keeps the files'
assert s.count(old)==1
changed=s.replace(old, '  kendex refresh --scope project --yes --leave --discard-edits\nfi\n# refresh keeps the files')
assert changed != s; p.write_text(changed)
DISCARD_CONTROL
      commit "$repo"
      git -C "$repo" push -q origin main
    elif [ "$row" = baseline ]; then
      historical_refresh_files b315ac64 "$TMP/legacy-runner" skills/review-gate/scripts
      cp -R "$TMP/legacy-runner/skills/review-gate/scripts/." "$repo/refresh/"
      commit "$repo"
      git -C "$repo" push -q origin main
    fi
    run_real_refresh
    items=2
    case "$row" in local | upstream | shared) items=1 ;; esac
    if [ "$row" = discard-control ] || [ "$row" = baseline ]; then
      if ! real_refresh_preserved "$items" &&
          grep -qxF 'refresh --scope project --yes --leave --discard-edits' "$TMP/state/kendex" &&
          ! cmp -s "$real_root/before/.agents/skills/probe/SKILL.md" "$repo/.agents/skills/probe/SKILL.md"; then
        ok "control: $row breaks byte preservation"
      else bad "$row discard control" "$OUT"; fi
    elif real_refresh_preserved "$items"; then ok "$row preserves exact edit bytes and refuses before adoption or publication"
    else bad "$row real edit preservation" "$OUT"; fi
  done
  # An unmanaged render is another real CLI conflict producer. It is not a
  # hold from holds.rs, even when the same run also holds a hand-edited item.
  for row in non-hold mixed same-unmanaged same-orphan truncated failed count-control record-control; do
    real_refresh_fixture "$row"
    KENDEX_OUTPUT=normal
    case "$row" in
      non-hold | mixed)
        mkdir -p "$real_root/git/owner/catalog/skills/unmanaged" "$repo/.agents/skills/unmanaged"
        cp "$real_root/git/owner/catalog/skills/probe/SKILL.md" "$real_root/git/owner/catalog/skills/unmanaged/SKILL.md"
        file_edit "$real_root/git/owner/catalog" skills/unmanaged/SKILL.md 1 '^name: probe$' 's/^name: probe$/name: unmanaged/'
        commit "$real_root/git/owner/catalog"
        printf '\n[skills.unmanaged]\nsource = "cat"\n' >>"$repo/kendex.toml"
        printf 'Unmanaged content.\n' >"$repo/.agents/skills/unmanaged/SKILL.md"
        expected_error='refresh-error=conflict-record value=skill unmanaged for Claude Code: '
        if [ "$row" = non-hold ]; then
          sed '/^Hand edit\.$/d' "$repo/.agents/skills/probe/SKILL.md" >"$real_root/unedited"
          cp "$real_root/unedited" "$repo/.agents/skills/probe/SKILL.md"
        fi ;;
      same-unmanaged | same-orphan | record-control)
        mkdir -p "$real_root/git/owner/catalog/agents"
        printf '%s\n' '---' 'name: writer' 'description: fixture agent' '---' 'Upstream content.' >"$real_root/git/owner/catalog/agents/writer.md"
        commit "$real_root/git/owner/catalog"
        if [ "$row" = same-orphan ]; then
          file_edit "$repo" kendex.toml 1 '^harnesses = \["claude"\]$' \
            's/harnesses = \["claude"\]/harnesses = ["claude", "codex"]/'
        fi
        printf '\n[agents.writer]\nsource = "cat"\n' >>"$repo/kendex.toml"
        (cd -- "$repo" && env -i PATH="$PATH" HOME="$real_root/home" KENDEX_REAL_HOME=1 \
          GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
          KENDEX_GIT_BASE="file://$real_root/git" KENDEX_UI=plain "$REAL_KENDEX" refresh --scope project --yes --leave)
        printf 'Hand edit.\n' >>"$repo/.claude/agents/writer.md"
        if [ "$row" = same-orphan ]; then
          printf '\n# Hand edit.\n' >>"$repo/.codex/agents/writer.toml"
          file_edit "$repo" kendex.toml 1 '^harnesses = \["claude", "codex"\]$' \
            's/harnesses = \["claude", "codex"\]/harnesses = ["claude"]/'
          expected_error='refresh-error=conflict-record value=agent writer for Codex: no longer wanted, but its files were edited on disk'
        else
          mkdir -p "$repo/.codex/agents"
          printf '# Unmanaged content.\n' >"$repo/.codex/agents/writer.toml"
          file_edit "$repo" kendex.toml 1 '^harnesses = \["claude"\]$' \
            's/harnesses = \["claude"\]/harnesses = ["claude", "codex"]/'
          expected_error='refresh-error=conflict-record value=agent writer for Codex: '
        fi ;;
      truncated | count-control)
        KENDEX_OUTPUT=truncated
        expected_error='refresh-error=conflict-count value=1 held=0' ;;
      failed)
        KENDEX_OUTPUT=failed
        expected_error='refresh-error=refresh value=17' ;;
    esac
    publish_real_fixture
    if [ "$row" = count-control ]; then
      python3 - "$runner" <<'COUNT_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
old = 'if [ "${conflict_count:-0}" != "$held_count" ]; then'
assert s.count(old) == 1
changed = s.replace(old, 'if false; then # ' + old)
assert changed != s
p.write_text(changed)
COUNT_CONTROL
      commit "$repo"
      git -C "$repo" push -q origin main
    elif [ "$row" = record-control ]; then
      python3 - "$runner" <<'RECORD_CONTROL'
from pathlib import Path
import sys
p = Path(sys.argv[1]).resolve()
s = p.read_text()
old = '            exit 1 ;;\n        esac'
assert s.count(old) == 1
changed = s.replace(old, '            continue ;; # ' + old.splitlines()[0].strip() + '\n        esac')
assert changed != s
p.write_text(changed)
RECORD_CONTROL
      commit "$repo"
      git -C "$repo" push -q origin main
    fi
    run_real_refresh
    if [ "$row" = count-control ] || [ "$row" = record-control ]; then
      # Mutants retain the conflict diagnostic, so assert the later refusal
      # rather than treating that diagnostic as proof of an early exit.
      items=0
      [ "$row" != record-control ] || items=2
      if real_refresh_stopped "refresh-error=render-edited value=$items" &&
          grep -qxF "refresh-error=render-edited value=$items" <<<"$OUT"; then
        ok "control: $row bypass misclassifies a conflict as an edit hold"
      else bad 'conflict count control' "$OUT"; fi
    elif real_refresh_stopped "$expected_error"; then
      if { grep -qF 'Hand edit.' "$repo/.agents/skills/probe/SKILL.md" || [ "$row" = non-hold ]; } &&
          { { [ "$row" != same-unmanaged ] && [ "$row" != same-orphan ]; } || grep -qF 'Hand edit.' "$repo/.claude/agents/writer.md"; } &&
          { [ "$row" != same-orphan ] || grep -qF '# Hand edit.' "$repo/.codex/agents/writer.toml"; }; then
        ok "$row stops before any discard or publication"
      else bad "$row preserved edit" "$OUT"; fi
    else bad "$row refusal" "$OUT"; fi
  done
  # A harnesses pin in the consumer's own manifest narrows the hook another
  # hook requires, so verify withholds the requirer and fails. The run
  # publishes the refresh as a draft that names each finding and its
  # manifest line, and arms and lands nothing. The retained row reruns on the
  # new row's draft, armed meanwhile: the identical tree publishes no head,
  # and the run disarms the draft before it renames the finding. The current
  # row commits the render on the default branch, so nothing carries the
  # finding and verify's exit stands. The runner this change replaced stops
  # at verify with no pull request.
  cp "$TMP/state/start-state.json" "$TMP/held-start-state.json"
  for row in new retained existing current before-control; do
    if [ "$row" = retained ]; then
      retained_head="$(git --git-dir="$real_root/remote" rev-parse refs/heads/kendex/refresh)"
      printf '1\n' >"$TMP/state/pr"
      : >"$TMP/state/pr-draft"
      : >"$TMP/state/creates"
      : >"$TMP/state/calls"
      rm -f -- "${TMP:?}/state/body"
      jq '.data.repository.pullRequest.autoMergeRequest = {enabledAt: "2026-11-21T03:00:00Z"}' \
        "$TMP/held-start-state.json" >"$TMP/state/start-state.json"
    else
      real_refresh_fixture "held-$row"
      file_edit "$repo" .agents/skills/probe/SKILL.md 1 '^Hand edit\.$' '/^Hand edit\.$/d'
      hooks="$real_root/git/owner/catalog/hooks"
      mkdir -p "$hooks"
      printf '%s\n' '#!/usr/bin/env bash' '# ---' '# name: needer' '# event: PreToolUse' '# matcher: Bash' \
        '# description: needs its helper' '# requires: [helper]' '# ---' 'exit 0' >"$hooks/needer.sh"
      printf '%s\n' '#!/usr/bin/env bash' '# ---' '# name: helper' '# event: PreToolUse' '# matcher: Bash' \
        '# description: helps' '# ---' 'exit 0' >"$hooks/helper.sh"
      chmod +x "$hooks/needer.sh" "$hooks/helper.sh"
      # A catalog offers hooks only where its manifest names it a catalog.
      printf 'is_source_catalog = true\n' >"$real_root/git/owner/catalog/kendex.toml"
      commit "$real_root/git/owner/catalog"
      printf '[hooks.needer]\nsource = "cat"\n[hooks.helper]\nsource = "cat"\nharnesses = ["codex"]\n' >>"$repo/kendex.toml"
      pin_line="$(grep -nxF 'harnesses = ["codex"]' "$repo/kendex.toml" | cut -d: -f1)"
      if [ "$row" = current ]; then
        for verb in refresh apply; do
          (cd -- "$repo" && env -i PATH="$PATH" HOME="$real_root/home" KENDEX_REAL_HOME=1 \
            GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
            KENDEX_GIT_BASE="file://$real_root/git" KENDEX_UI=plain "$REAL_KENDEX" "$verb" --scope project --yes --leave)
        done
      fi
      # The historical runner is committed, so it starts from a clean tree.
      if [ "$row" = before-control ]; then
        historical_refresh_files a9a3f081d78d51c7e247bdf8eaddc6318a02d334 "$TMP/unheld-release" \
          refresh/refresh-consumer.sh refresh/refresh-report.py refresh/lib skills/review-gate
        cp -R "$TMP/unheld-release/refresh/." "$repo/refresh/"
        unheld_package="$TMP/unheld-release/skills/review-gate"
        cp -R "$unheld_package/scripts/lib" "$repo/.agents/skills/review-gate/scripts/"
        cp "$unheld_package/retired-settings.json" "$repo/.agents/skills/review-gate/"
      fi
      publish_real_fixture
      [ "$row" != existing ] || printf '1\n' >"$TMP/state/pr"
    fi
    for marker in refreshed push-refused arm-attempted armed queued merged arm-state.json disarm-attempted; do
      rm -f -- "${TMP:?}/state/$marker"
    done
    main_before="$(git -C "$repo" rev-parse main)"
    REAL_LAND_TOKEN=land-token
    run_real_refresh
    unset REAL_LAND_TOKEN
    case "$row" in
      before-control)
        if [ "$RC" -ne 0 ] && [ "$(tail -n 1 "$TMP/state/kendex")" = 'verify --scope project' ] &&
            [ ! -s "$TMP/state/creates" ] &&
            ! git --git-dir="$real_root/remote" show-ref --verify --quiet refs/heads/kendex/refresh; then
          ok 'control: the runner before the held route stops at verify with no pull request'
        else bad 'held control' "$OUT"; fi ;;
      current)
        # kendex verify exits 1 on any failure.
        if [ "$RC" -eq 1 ] && grep -qxF 'refresh-verify=held project=.' <<<"$OUT" &&
            grep -qxF 'refresh-error=verify value=1' <<<"$OUT" &&
            ! grep -qE '^api --method (POST|PATCH) repos/acme/test/pulls' "$TMP/state/calls" &&
            ! git --git-dir="$real_root/remote" show-ref --verify --quiet refs/heads/kendex/refresh; then
          ok 'held current: a withheld declaration with nothing to publish keeps the verify failure'
        else bad 'held current' "$OUT"; fi ;;
      *)
        held=no
        if [ "$RC" -eq 0 ] &&
            head="$(git --git-dir="$real_root/remote" rev-parse refs/heads/kendex/refresh)" &&
            grep -qxF "refresh-state=held pr=1 class=render head=$head" <<<"$OUT" &&
            grep -qxF 'refresh-verify=held project=.' <<<"$OUT" &&
            grep -qxF 'refresh-land=skipped value=verify' <<<"$OUT" &&
            [ "$(git --git-dir="$real_root/remote" rev-parse refs/heads/main)" = "$main_before" ] &&
            git --git-dir="$real_root/remote" cat-file -e "$head:kendex.toml" &&
            grep -qF -- '- hook `needer`: withheld: ' "$TMP/state/body" &&
            grep -qF "(\`kendex.toml\` line $pin_line: \`harnesses = [\"codex\"]\`)" "$TMP/state/body" &&
            ! grep -qE '^pr merge 1 --repo acme/test --(auto|squash)|^git push main |^pr ready 1 --repo acme/test$' "$TMP/state/calls"; then
          case "$row" in
            new)
              if grep -qxF created "$TMP/state/creates" && grep -qF -- '-F draft=true --jq .number' "$TMP/state/calls" &&
                  ! grep -q '^pr merge ' "$TMP/state/calls"; then held=yes; fi ;;
            retained)
              # The pull request is already a draft, so the held run changes
              # no draft state.
              if [ "$head" = "$retained_head" ] && ! grep -qxF 'git push' "$TMP/state/calls" &&
                  [ ! -s "$TMP/state/creates" ] && grep -qF 'api --method PATCH repos/acme/test/pulls/1 ' "$TMP/state/calls" &&
                  grep -qxF 'pr merge 1 --repo acme/test --disable-auto' "$TMP/state/calls" &&
                  ! grep -q '^pr ready ' "$TMP/state/calls"; then held=yes; fi ;;
            existing)
              if [ ! -s "$TMP/state/creates" ] && grep -qF 'api --method PATCH repos/acme/test/pulls/1 ' "$TMP/state/calls" &&
                  grep -qxF 'pr ready 1 --repo acme/test --undo' "$TMP/state/calls" &&
                  ! grep -q '^pr merge ' "$TMP/state/calls"; then held=yes; fi ;;
          esac
        fi
        if [ "$held" = yes ]; then ok "held $row: a withheld declaration publishes a draft that names the finding and its manifest line"
        else bad "held $row" "$OUT"; fi ;;
    esac
    : >"$TMP/state/pr"
    rm -f -- "${TMP:?}/state/pr-draft"
    cp "$TMP/held-start-state.json" "$TMP/state/start-state.json"
  done
fi
printf 'pass: %s   fail: %s\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
