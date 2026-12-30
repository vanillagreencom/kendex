#!/usr/bin/env bash
# bash-runtime: 4
# Surface: linear.sh owner-ask projects, imports, restores and closes mailbox asks.
# Inputs: skills/linear/scripts/, skills/linear/tests/lib/owner-ask-fixture.py,
# skills/mailbox/scripts/, skills/orch/scripts/, skills/orch/references/secret-value.ere.

set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/assert.sh
source "$SCRIPT_DIR/lib/assert.sh"
assert_tmpdir TMP_ROOT
SKILL_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
mkdir -p "$TMP_ROOT/.agents/skills" "$TMP_ROOT/bin"
cp -R "$SKILL_DIR" "$TMP_ROOT/.agents/skills/linear"
cp -R "$SKILL_DIR/../mailbox" "$TMP_ROOT/.agents/skills/mailbox"
git -C "$TMP_ROOT" init -q
git -C "$TMP_ROOT" config gc.auto 0
git -C "$TMP_ROOT" config maintenance.auto false
cp "$SCRIPT_DIR/lib/owner-ask-fixture.py" "$TMP_ROOT/bin/curl"
chmod +x "$TMP_ROOT/bin/curl"
export OWNER_ASK_FIXTURE="$TMP_ROOT/fixture.db"
export PATH="$TMP_ROOT/bin:$PATH" LINEAR_API_KEY_OVERRIDE=test-token
export LINEAR_APP_TOKEN='' LINEAR_CLIENT_ID='' LINEAR_CLIENT_SECRET=''
export LINEAR_OWNER_ASK_TEAM='11111111-1111-4111-a111-111111111111'
export LINEAR_OWNER_ASK_PROJECT='22222222-2222-4222-a222-222222222222'
export ORCH_OWNER_EMAIL='owner@example.test' LINEAR_TEAM="$LINEAR_OWNER_ASK_TEAM"
export LINEAR_RETRY_BASE_DELAY=0
cd "$TMP_ROOT"

adapter() { "$BASH" .agents/skills/linear/scripts/linear.sh owner-ask "$@"; }
fixture() { python3 "$SCRIPT_DIR/lib/owner-ask-fixture.py" "$@"; }
fixture init
ask() {
    local identity
    identity=$(jq -cn --arg id "$1" --arg text "$2" '{origin:"origin-fixture",id:$id,issue:"OTHER-1",
       blocked_refs:["OTHER-2"],ask_type:"decision", text:$text,at:"2026-11-29T12:00:00Z"}') || return 1
    adapter reserve <<<"$identity" | jq -c --argjson request "$identity" '$request + .'
}

picture_files() {
    mkdir -p tmp/progress-reports tmp/other-reports
    [[ -d .agents/skills/orch ]] || cp -R "$SKILL_DIR/../orch" .agents/skills/orch
    python3 - <<'PY'
from base64 import b64decode
from pathlib import Path
image = b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aR0cAAAAASUVORK5CYII=")
for name in ("first.png", "second.png", "refused.png", "private.png", "caption.png", "xoxb-example12345.png", "slow.png"):
    Path("tmp/progress-reports", name).write_bytes(image)
Path("tmp/other-reports/outside.png").write_bytes(image)
for index in range(1, 7):
    Path("tmp/progress-reports", f"preview-{index}.png").write_bytes(image)
with Path("tmp/progress-reports/private.png").open("ab") as out:
    out.write(b"\nxoxb-example12345\n")
PY
}

picture_projection() {
    local request key binding issue before name relation gate question gate_request descriptions trace started elapsed
    picture_files
    request=$(ask pictures 'Which preview should ship?' | jq -c --arg dir "$PWD/tmp/progress-reports" '
      . + {options:["First","Second"], pictures:[
        {path:($dir+"/first.png"), caption:"Before"},
        {path:($dir+"/missing.png"), caption:"Unavailable"},
        {path:($dir+"/refused.png"), caption:"Rejected"},
        {path:($dir | sub("/progress-reports$"; "/other-reports/outside.png")), caption:"Outside"},
        {path:($dir+"/private.png"), caption:"Blocked bytes"},
        {path:($dir+"/caption.png"), caption:"xoxb-example12345"},
        {path:($dir+"/xoxb-example12345.png"), caption:"Blocked filename"},
        {path:($dir+"/second.png"), caption:"After"}]}')
    key=$(jq -r '.key' <<<"$request")
    assert_eq "an absent unpresented recovery uploads no pictures" "$(adapter recover <<<"$request")" null
    assert_eq "absent recovery sends no file operations" "$(fixture picture-trace)" '[]'
    if OWNER_ASK_REFUSE_UPLOAD=refused.png OWNER_ASK_SWAP_FILE="$PWD/tmp/progress-reports/first.png" \
        OWNER_ASK_LOSE_CREATE="$key" OWNER_ASK_FAIL_READBACK="$key" adapter project <<<"$request" >picture-binding 2>picture-error; then
        echo "an unread picture issue should leave no confirmed binding" >&2
        exit 1
    fi
    issue=$(fixture issue "$key")
    printf 'Picture projection description:\n%s\n' "$(jq -r .description <<<"$issue")"
    for name in first.png second.png; do
        assert_contains "the issue shows $name inline" "$(jq -r .description <<<"$issue")" "](https://uploads.linear.app/$name)"
    done
    assert_jq "question, captions, and choices have the requested order" "$issue" '
      .description | test("Which preview should ship\\?(.|\\n)*Before(.|\\n)*missing\\.png(.|\\n)*refused\\.png(.|\\n)*After(.|\\n)*Options")
        and (contains("xoxb-example12345") | not)'
    before=$(fixture picture-trace)
    assert_jq "only permitted files are copied to Linear before one create" "$before" '
      .[-1] == "issue_create" and
      (.[0:-1] | sort) == ["image_put","image_put","upload:first.png","upload:refused.png","upload:second.png"]'
    binding=$(adapter project <<<"$request")
    relation=$(jq -er '.relations[0].id' <<<"$binding")
    fixture remove-blocker "$relation"
    request=$(jq -c --argjson binding "$binding" '. + {binding:$binding,url:"https://slack.example.test/late"}' <<<"$request")
    assert_jq "a retry repairs the missing relation and attaches the late thread" "$(adapter project <<<"$request")" '
      (.relations | length) == 2 and .conversation.url == "https://slack.example.test/late"'
    assert_eq "the existing issue was never uploaded or created again" "$(fixture picture-trace)" "$before"
    assert_contains "the issue names the file outside the configured progress directory" \
        "$(jq -r .description <<<"$issue")" "outside.png"
    mv .agents/skills/orch/references/secret-value.ere saved-pattern
    for gate in matched unavailable invalid; do
        question='Which alternative should ship?'
        case "$gate" in
            matched) cp saved-pattern .agents/skills/orch/references/secret-value.ere
                     question='Should we disclose xoxb-example12345?' ;;
            unavailable) mv .agents/skills/orch/references/secret-value.ere displaced-pattern ;;
            invalid) printf '[\n' >.agents/skills/orch/references/secret-value.ere ;;
        esac
        gate_request=$(ask "picture-gate-$gate" "$question" |
            jq -c --argjson pictured "$request" '.pictures = $pictured.pictures')
        binding=$(adapter project <<<"$gate_request")
        descriptions=$(fixture issue "$(jq -r '.issue_id' <<<"$binding")")
        assert_contains "$gate: the existing question text still reaches the issue" "$(jq -r .description <<<"$descriptions")" "$question"
        assert_jq "$gate: placeholders omit unchecked names and captions" "$descriptions" '
          .description | contains("Picture 1") and (contains("first.png") or contains("Before") | not)'
        before=$(jq -c '. + ["issue_create"]' <<<"$before")
        assert_eq "$gate: blocked picture work starts no file request" "$(fixture picture-trace | jq -c .)" "$before"
    done
    mv saved-pattern .agents/skills/orch/references/secret-value.ere
    gate_request=$(ask "picture-timeout" 'Which time-limited picture is helpful?' | jq -c --arg dir "$PWD/tmp/progress-reports" '
      . + {pictures:["slow","preview-1","preview-2","refused","preview-3","preview-4","preview-5"]
        | map({path:($dir+"/"+.+".png"),caption:.})}')
    started=$SECONDS
    binding=$(_KENDEX_OWNER_ASK_ELAPSED=20 OWNER_ASK_STALL_UPLOAD=slow.png OWNER_ASK_REFUSE_UPLOAD=refused.png \
        adapter project <<<"$gate_request" 2>picture-timeout-error)
    elapsed=$((SECONDS - started))
    printf 'With 20 seconds already used by the pass, Linear confirmed the issue in %s seconds.\n' "$elapsed"
    assert "pictures get the remaining ten seconds, with time for issue confirmation" test "$elapsed" -le 14
    assert_contains "the remaining picture budget elapsed" "$(<picture-timeout-error)" picture-phase-timeout
    assert "the timed-out PUT released its process-owned lock" fixture stalled-upload-stopped
    descriptions=$(fixture issue "$(jq -r '.issue_id' <<<"$binding")")
    assert_jq "slow and refused uploads leave only their own placeholders, in manifest order" "$descriptions" '
      [.description | split("\n")[] |
        if startswith("![") then capture("\\(https://uploads\\.linear\\.app/(?<file>[^)]+)\\)$").file
        elif endswith(" is unavailable.") then . else empty end]
      == ["slow.png is unavailable.","preview-1.png","preview-2.png","refused.png is unavailable.",
          "preview-3.png","preview-4.png","preview-5.png"]'
    trace=$(fixture picture-trace)
    adapter project <<<"$gate_request" >/dev/null
    assert_eq "retry finds the timed-out image's issue without new image writes" "$(fixture picture-trace)" "$trace"
}

picture_throughput() {
    local request binding issue inline
    local -x OWNER_ASK_FIXTURE="$TMP_ROOT/throughput.db"
    fixture init
    picture_files
    request=$(ask six-previews 'Which of these six previews should ship?' | jq -c --arg dir "$PWD/tmp/progress-reports" '
      . + {pictures:[range(1;7) | {path:($dir+"/preview-\(.).png"),caption:"Preview \(.)"}]}')
    binding=$(OWNER_ASK_PUT_BARRIER=4 OWNER_ASK_PUT_DELAY=2 adapter project <<<"$request")
    issue=$(fixture issue "$(jq -r '.issue_id' <<<"$binding")")
    inline=$(jq -c '[.description | scan("https://uploads\\.linear\\.app/preview-[0-9]+\\.png") | split("/")[-1]]' <<<"$issue")
    printf 'Linear placed %s of six pictures on the confirmed issue.\n' "$(jq 'length' <<<"$inline")"
    assert_eq "six two-second pictures finish before the issue create in manifest order" "$inline" \
        '["preview-1.png","preview-2.png","preview-3.png","preview-4.png","preview-5.png","preview-6.png"]'
    assert_eq "six uploads overlap with a peak of four in-flight PUTs" "$(fixture picture-peak)" 4
}

if [[ ${1:-} == --pictures ]]; then
    picture_projection
    picture_throughput
    exit
fi
if [[ ${1:-} == --picture-throughput ]]; then
    picture_throughput
    exit
fi

first=$(ask one 'Should we continue?' | jq -c '. + {options:["Continue","Stop"],recommend:"Continue",url:"https://slack.example.test/thread"}')
second=$(ask two 'Which result should we publish?')
first_key=$(jq -r '.key' <<<"$first")
second_key=$(jq -r '.key' <<<"$second")
assert_jq "reserve makes a stable UUIDv4" "$first" '.key | test("^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")'
assert_ne "distinct asks on one issue keep distinct reservations" "$first_key" "$second_key"
assert_eq "reservation is stable across independent invocations" "$first_key" \
    "$(adapter reserve <<<"$first" | jq -r '.key')"
assert_jq "reserving makes zero requests" "$(fixture readings)" '.requests == 0'
if LINEAR_OWNER_ASK_TEAM='' LINEAR_OWNER_ASK_PROJECT='' adapter project <<<"$first" >disabled 2>disabled-error; then
    echo "disabled projection made a write" >&2
    exit 1
fi
assert_jq "disabled projection makes zero requests" "$(fixture readings)" '.requests == 0'

# Both commands read absence before the fixture allows either create to commit.
# The winning mutation's response is lost after the server persists the issue.
export OWNER_ASK_CONCURRENT="$first_key" OWNER_ASK_LOSE_CREATE="$first_key"
adapter project <<<"$first" >binding-a 2>error-a & a=$!
adapter project <<<"$first" >binding-b 2>error-b & b=$!
rc_a=0 rc_b=0
wait "$a" || rc_a=$?
wait "$b" || rc_b=$?
if [[ "$rc_a" != 0 || "$rc_b" != 0 ]]; then cat error-a error-b >&2; exit 1; fi
assert_eq "simultaneous and lost create return the same confirmed binding" "$(<binding-a)" "$(<binding-b)"
assert_jq "one issue and two native relations after both requests" "$(fixture readings)" \
    '.issues == 1 and .issue_creates == 2 and .lost_creates == 1 and .relations == 2'
unset OWNER_ASK_CONCURRENT OWNER_ASK_LOSE_CREATE

# A fresh process can recover the issue even when the create and first readback were lost.
if OWNER_ASK_LOSE_CREATE="$second_key" OWNER_ASK_FAIL_READBACK="$second_key" \
    adapter project <<<"$second" >lost-binding 2>lost-binding-error; then
    echo "an unread create should leave no confirmed binding" >&2
    exit 1
fi
assert_eq "a lost readback returns no binding" "$(<lost-binding)" ""
if OWNER_ASK_FAIL_READBACK="$second_key" adapter recover <<<"$second" >unread-recovery 2>unread-recovery-error; then
    echo "an unread recovery should refuse" >&2
    exit 1
fi
assert_contains "recovery distinguishes unread from absent" "$(<unread-recovery-error)" "cause=issue-read-unavailable"
assert_eq "an unread recovery returns no binding" "$(<unread-recovery)" ""
assert_eq "a missing existing-only projection returns null" "$(adapter recover <<<"$(ask absent 'Should we wait?')")" null
binding2=$(adapter recover <<<"$second")
binding2_with_request=$(jq -c --argjson binding "$binding2" '. + {binding:$binding}' <<<"$second")
assert_eq "lost create is read back from the reserved UUID" "$binding2" "$(adapter project <<<"$binding2_with_request")"
assert_jq "two independent asks block both cross-team issues" "$(fixture readings)" \
    '.issues == 2 and .relations == 4 and .issue_creates == 3 and .lost_creates == 2 and .source_unchanged'
assert_jq "binding identifies the destination, owner, origin and blockers" "$binding2" \
    '.issue_id == .key and (.owner_id | length) > 0 and (.origin_issue_id | length) > 0 and .origin_identifier == "OTHER-1" and (.relations | length) == 2'
# Exercise the same classifier used for verified bindings and launch blockers.
verdicts=$(
    source "$SKILL_DIR/scripts/lib/formatters.sh"
    cases=$(jq -cn --arg key "$first_key" --arg other "$second_key" --argjson projected "$(fixture issue "$first_key")" '
      ($projected.description | split("\n")[-1]) as $footer
      | [
        {description: $projected.description, expected: true},
        {description: ($projected.description + "\n\n"), expected: true},
        {description: ("<!-- kendex-owner-ask: " + $key + " -->\n\nQuestion"), expected: true},
        {description: ("Question\n\n" + $footer + "\n\nMore text"), expected: false},
        {description: ("Question\n\n`kendex-owner-ask: " + $other + "`"), expected: false},
        {description: ("Question " + $footer), expected: false},
        {description: ("Question\n<!-- kendex-owner-ask: " + $key + " -->"), expected: false}
      ] | map(. + {id: $key, state: {name:"Verifying", type:"started"}})')
    jq -c "$ISSUE_RELATION_JQ"'map(. + {owner_ask:issue_owner_ask, blocks:issue_blocks_launch})' <<<"$cases"
)
assert_jq "only exact legacy first-line or final inline markers hold Verifying launches" "$verdicts" \
    'all(.[]; .owner_ask == .expected and .blocks == .expected)'
list=$("$BASH" .agents/skills/linear/scripts/linear.sh issues list --select owed --all-projects)
assert_jq "safe selection classifies ask issues by exact UUID marker" "$list" \
    'length == 4 and ([.[] | select(.owner_ask)] | length) == 2 and any(.[]; .id == "OTHER-1" and .owner_ask == false)'
if LINEAR_TEAM='' "$BASH" .agents/skills/linear/scripts/linear.sh issues activate "$first_key" >activation 2>activation-error; then
    echo "activation started an owner issue" >&2
    exit 1
fi
assert_contains "the activation refusal names the owner ask" "$(<activation-error)" "refused=owner-ask"
assert_jq "activation makes no state mutation" "$(fixture readings)" '.state_writes == 0'

# Every relation writer refuses an owner-ask issue on either side before any
# write. The fixture counts relation validation and create requests and
# answers each with an error, so a refusal that let the write go on still exits
# nonzero: the zero count, not the exit, proves no request was sent.
while IFS='|' read -r label args; do
    [[ -n "$label" ]] || continue
    read -r -a argv <<<"${args//ASK/$first_key}"
    if LINEAR_TEAM='' "$BASH" .agents/skills/linear/scripts/linear.sh issues "${argv[@]}" >relation 2>relation-error; then
        echo "$label: wrote a relation to an owner ask" >&2
        exit 1
    fi
    assert_contains "$label: the refusal names the owner ask" "$(<relation-error)" "linear: refused=owner-ask issue=$first_key"
    assert_jq "$label: no relation request is sent" "$(fixture readings)" '.relation_requests == 0'
done <<'ROWS'
block by an owner ask|block OTHER-1 --by ASK
add-relation from an owner ask with --blocks|add-relation ASK --blocks OTHER-2
add-relation to an owner ask with --related|add-relation OTHER-1 --related ASK
ROWS

first_binding=$(<binding-a)
projected=$("$BASH" .agents/skills/linear/scripts/linear.sh issues get "$first_key" --format raw)
assert_jq "the decision issue includes the question and choices" "$projected" \
    '.issue.title == "Should we continue?" and (.issue.description | contains("- Continue") and
       contains("Recommendation: Continue"))'
adapter project <<<"$(jq -c '.do = "Decide whether to continue."' <<<"$first")" >/dev/null
assert_eq "reprojecting an existing issue keeps its original title" \
    "$("$BASH" .agents/skills/linear/scripts/linear.sh issues get "$first_key" --format raw | jq -r '.issue.title')" \
    "Should we continue?"
assert_jq "the projection binds the one verified conversation URL" "$first_binding" \
    '.conversation.url == "https://slack.example.test/thread" and (.conversation.id | length) > 0'

event_request=$(jq -cn --argjson first "$first" --argjson second "$second" --argjson b1 "$first_binding" --argjson b2 "$binding2" '
    {bindings:[($first | {origin,id,key,resolved:false,binding:$b1}),
     ($second | {origin,id,key,resolved:false,binding:$b2})]}')
fixture owner-events "$first_key" "$second_key"
batch=$(adapter events <<<"$event_request")
assert_jq "the bound read follows comment and history continuation for the owner" "$batch" \
    '[.events[].kind] == ["comment","comment","bare_close"] and
     all(.events[]; .idempotency_key == ("linear:" + .source_id)) and
     any(.events[]; .kind == "bare_close" and .current and .candidate_ids == []) and (.bindings | length) == 2'
assert_jq "the bare close names the projected item and retains the event identity" "$batch" \
    "any(.events[]; .kind == \"bare_close\" and .key == \"$second_key\" and
      .source_id == \"owner-done\" and .idempotency_key == \"linear:owner-done\" and
      .text == \"Owner Task on BRAD-${second_key:0:8}: what did you decide or do when you moved this issue to Done?\")"
assert_jq "events batches bound IDs into one request including both first pages" "$(fixture readings)" \
    '.event_batches == 1 and .event_continuations == 2'
restore_request=$(jq -c --argjson binding "$binding2" \
    --arg event "$(jq -r '.events[] | select(.kind == "bare_close") | .idempotency_key' <<<"$batch")" \
    '. + {binding:$binding,event_id:$event}' <<<"$second")
assert_jq "a bare close restores the prior open state" "$(adapter restore <<<"$restore_request")" \
    '.restored and .state_id == .open_state_id and .state_type == "unstarted"'
adapter restore <<<"$restore_request" >/dev/null

close_request=$(jq -c --argjson binding "$first_binding" '. + {binding:$binding, actor:"Owner",outcome:"Continue."}' <<<"$first")
export OWNER_ASK_LOSE_OUTCOME=1 OWNER_ASK_LOSE_DONE=1
closed=$(adapter close <<<"$close_request")
unset OWNER_ASK_LOSE_OUTCOME OWNER_ASK_LOSE_DONE
assert_jq "lost outcome and completion are confirmed by exact IDs" "$closed" \
    '.completed and (.outcome_id | length) > 0 and .state_id == .done_state_id'
assert_eq "repeated close returns the confirmed result" "$closed" "$(adapter close <<<"$close_request")"
source_comments=$("$BASH" .agents/skills/linear/scripts/linear.sh comments bulk-list OTHER-1)
assert_jq "only the exact adapter outcome ID is excluded from legacy owner replies" "$source_comments" \
    '."OTHER-1" | length == 2 and any(.[]; .owner_ask_outcome == true)
      and any(.[]; .id == "independent-owner" and .owner_ask_outcome != true
        and (.body | startswith("<!-- kendex-owner-ask-outcome: ")))'
fixture bulk-provenance
hand_read=$(OWNER_ASK_BULK_PAGES=1 "$BASH" .agents/skills/linear/scripts/linear.sh comments bulk-list OTHER-1 --format=safe)
assert_jq "a paged safe hand read distinguishes same-owner automation and unconfirmed provenance" "$hand_read" '
    ."OTHER-1" | (map({key: .id, value: .}) | from_entries) as $rows
    | $rows["independent-owner"] as $human | $rows["source-automation"] as $automated
    | ($human.user_id | length) > 0 and $human.user_id == $automated.user_id
      and ($human | has("bot_actor_id") and .bot_actor_id == null)
      and $automated.bot_actor_id == "bot"
      and ($rows["source-unread-provenance"] | type == "object" and (has("bot_actor_id") | not))'
fixture archive-issue "$first_key"
fixture late-comment "$first_key" "$(jq -r '.outcome_id' <<<"$closed")"
settled=$(jq -c '.bindings[0].resolved = true' <<<"$event_request")
assert_jq "an archived settled ask reads late owner replies and ignores events using the same actor" \
    "$(adapter events <<<"$settled")" \
    '([.events[] | select(.id == "one" and .kind == "comment")] | length) == 3 and
     ([.events[] | select(.id == "one" and .kind == "bare_close")] | length) == 0'
assert_jq "one outcome and two writes across both State actions" "$(fixture readings)" \
    '.outcome_writes == 1 and .state_writes == 2 and .relations == 4 and .source_unchanged'

refs=$("$BASH" .agents/skills/linear/scripts/linear.sh issues bulk-get OTHER-1 --format raw)
assert_jq "both native blocker identities remain, with only the second still open" "$refs" \
    ".issues.nodes[0].inverseRelations.nodes | length == 2
      and any(.[]; .type == \"blocks\" and .issue.id == \"$first_key\" and .issue.state.type == \"completed\")
      and any(.[]; .type == \"blocks\" and .issue.id == \"$second_key\" and .issue.state.type == \"unstarted\")"

missing=$(jq -er '.relations[0].id' <<<"$binding2")
fixture remove-blocker "$missing"
assert_jq "a removed adapter blocker is reported by the batched state read" "$(adapter events <<<"$settled")" \
    '.bindings | any(.[]; .id == "two" and .needs_project == true)'
assert_eq "repair restores the original relation UUID" "$binding2" "$(adapter project <<<"$binding2_with_request")"

before_link=$("$BASH" .agents/skills/linear/scripts/linear.sh issues get "$second_key" --format raw |
  jq -c '.issue.description')
export OWNER_ASK_LOSE_ATTACHMENT='https://slack.example.test/thread-2'
with_link=$(jq -c --arg url "$OWNER_ASK_LOSE_ATTACHMENT" '. + {url:$url}' <<<"$binding2_with_request")
linked=$(adapter project <<<"$with_link")
unset OWNER_ASK_LOSE_ATTACHMENT
assert_jq "a late verified thread is attached and read back after a lost response" "$linked" \
    '.conversation.url == "https://slack.example.test/thread-2" and (.conversation.id | length) > 0'
assert_eq "replaying the late URL returns the same attachment" "$linked" "$(adapter project <<<"$with_link")"
assert_eq "attaching the thread leaves the issue description unchanged" "$before_link" \
    "$("$BASH" .agents/skills/linear/scripts/linear.sh issues get "$second_key" --format raw | jq -c '.issue.description')"
assert_jq "there is one native attachment per conversation across retries" "$(fixture readings)" '.attachment_writes == 2'

task_opening='Owner Task: check the new report.'
task_steps='1. Open report 19.
2. Check its figures.'
lf_body="$task_opening

$task_steps"
crlf_body="$task_opening"$'\r\n\r\n1. Open report 19.\r\n2. Check its figures.'
# Matching the complete body or its first line must show the original body once.
# A distinct action still belongs before the body.
for task_case in lf crlf full distinct; do
    action="$task_opening"
    title="$task_opening"
    expected_body="$lf_body"
    case "$task_case" in
        lf) body="$lf_body" ;;
        crlf) body="$crlf_body"; expected_body="$crlf_body" ;;
        full)
            body="$lf_body"; action="$lf_body"
            title='Owner Task: check the new report. 1. Open report 19. 2. Check its figures.'
            ;;
        distinct) body="$task_steps" ;;
    esac
    task_request=$(ask "task-$task_case" "$body" | jq -c --arg do "$action" 'del(.issue,.blocked_refs) | . + {
      ask_type:"task", do:$do, evidence:"Report link",reference:"Report 19"}')
    task_binding=$(adapter project <<<"$task_request")
    task_issue=$("$BASH" .agents/skills/linear/scripts/linear.sh issues get "$(jq -r '.issue_id' <<<"$task_binding")" --format raw)
    assert_eq "$task_case: the action is the task title" "$(jq -r '.issue.title' <<<"$task_issue")" "$title"
    assert_eq "$task_case: action, steps and evidence appear once" \
        "$(jq -r '.issue.description | split("\n\n")[:-1] | join("\n\n")' <<<"$task_issue")" "$expected_body

Completion evidence: Report link

Source reference: Report 19"
    if [ "$task_case" = lf ]; then
        standalone="$task_request"
        standalone_binding="$task_binding"
    fi
done
assert_jq "a standalone task has no manufactured origin issue or blockers" "$standalone_binding" \
    '.issue_id == .key and .origin_issue_id == null and .relations == []'
fixture owner-completed-report "$(jq -r '.key' <<<"$standalone")"
standalone_events=$(jq -c --argjson binding "$standalone_binding" '{bindings:[{origin,id,key,resolved:false,binding:$binding}]}' <<<"$standalone")
assert_jq "a completion transition carries the owner's comment as a candidate, not a resolution" \
    "$(adapter events <<<"$standalone_events")" '.events | map(.kind) == ["comment","bare_close"]
    and .[1].current and .[1].candidate_ids == ["linear:report"]'
request=$(jq -c --argjson binding "$standalone_binding" '. + {binding:$binding}' <<<"$standalone")
assert_jq "a standalone task completes without an outcome comment" "$(adapter close <<<"$request")" \
    '.completed and .outcome_id == null'

child=$(ask four 'Continue with the waiting ask?' | jq -c --arg key "$second_key" '. + {issue:$key,blocked_refs:[]}')
child_binding=$(adapter project <<<"$child")
child_close=$(jq -c --argjson binding "$child_binding" '. + {binding:$binding,actor:"Owner",outcome:"Continue."}' <<<"$child")
# The prior version can have written the outcome before its Done move.
child_key=$(jq -r '.key' <<<"$child")
child_outcome=$(
    source .agents/skills/linear/scripts/lib/formatters.sh
    linear_effect_uuid kendex-owner-ask-outcome "$child_key"
)
fixture retained-outcome "$child_key" "$second_key" "$child_outcome"
before_close=$(fixture readings)
if adapter close <<<"$(jq -c '.outcome = "Conflicting result."' <<<"$child_close")" >conflicting-outcome 2>conflicting-outcome-error; then
    echo "projected close accepted a conflicting retained outcome" >&2
    exit 1
fi
assert_contains "conflicting retained outcome refuses" "$(<conflicting-outcome-error)" "cause=outcome-write-unconfirmed-or-conflicting"
assert_eq "a conflicting outcome makes no Done move" \
    "$(jq -r '.state_writes' <<<"$(fixture readings)")" "$(jq -r '.state_writes' <<<"$before_close")"
child_closed=$(adapter close <<<"$child_close")
assert_jq "retained old-heading outcome confirms the original ID and completes" "$child_closed" \
    ".completed and .state_id == .done_state_id and .outcome_id == \"$child_outcome\""
assert_eq "retained outcome is not written again" \
    "$(jq -r '.outcome_writes' <<<"$(fixture readings)")" "$(jq -r '.outcome_writes' <<<"$before_close")"
assert_jq "a projected ask excludes a different ask's verified outcome on its own issue" "$(adapter events <<<"$settled")" \
    "all(.events[]; .source_id != \"$child_outcome\")"

legacy=a54c6f77-50d1-4001-8000-000000000001
fixture legacy-root "$legacy"
legacy_request=$(jq -cn --arg root "$legacy"     '{origin:"old-origin",id:"prior-ask",issue:"OTHER-2",comment:$root,actor:"Owner",outcome:"Continue."}')
export OWNER_ASK_LOSE_OUTCOME=1
legacy_outcome=$(LINEAR_OWNER_ASK_TEAM='' LINEAR_OWNER_ASK_PROJECT='' adapter settle-legacy <<<"$legacy_request")
unset OWNER_ASK_LOSE_OUTCOME
assert_jq "a retained failure is settled under the exact original comment offline from projection settings" "$legacy_outcome" \
    '.comment_id == "a54c6f77-50d1-4001-8000-000000000001" and .outcome_id == "254c6f77-50d1-4001-8000-000000000001"'
assert_eq "a legacy replay keeps the already confirmed ruling" "$legacy_outcome" \
    "$(adapter settle-legacy <<<"$(jq -c '.outcome = "A retry summary."' <<<"$legacy_request")")"
if adapter settle-legacy <<<"$(jq -c '.issue = "OTHER-1"' <<<"$legacy_request")" >legacy-wrong 2>legacy-wrong-error; then
    echo "legacy outcome accepted a parent on another issue" >&2
    exit 1
fi
assert_contains "a legacy outcome refuses a parent from another issue" "$(<legacy-wrong-error)" "legacy-comment-binding-conflict"
fixture replace-owner "$second_key"
if adapter recover <<<"$second" >conflicting-recovery 2>conflicting-recovery-error; then
    echo "recovery accepted a conflicting owner binding" >&2
    exit 1
fi
assert_contains "recovery refuses a changed owner" "$(<conflicting-recovery-error)" "cause=issue-binding-conflict"
mixed=$(adapter events <<<"$settled")
assert_jq "a conflicting owner binding leaves the other ask readable" "$mixed" \
    '.failures == [{origin:"origin-fixture",id:"two",key:.failures[0].key,
      cause:"issue-binding-conflict",subject:.failures[0].key}] and
     (.bindings | map(.id)) == ["one"] and (.events | length) == 3'
fixture remove-issue "$second_key"
assert_jq "a confirmed missing issue leaves the other ask readable" "$(adapter events <<<"$settled")" \
    '(.failures | map(.cause)) == ["bound-issue-missing"] and (.bindings | map(.id)) == ["one"]'
if OWNER_ASK_FAIL_LOOKUP="$second_key" adapter events <<<"$settled" >unread 2>unread-error; then
    echo "unread API lookup should refuse the whole batch" >&2
    exit 1
fi
assert_eq "an unread API lookup prints no partial snapshot" "$(<unread)" ""

printf -v long_prefix 'Review the plan and %.0s' {1..12}
long_prefix=${long_prefix% }
for title_case in action markdown wildcards literal-markers long; do
    action=""
    case "$title_case" in
        action) body='Which plan? Choose today.'; action='Choose the next plan.'; expected="$action" ;;
        markdown)
            body=$'**[\\[KEN-1\\]](https://linear.app/fixture/issue/KEN-1)** asks for approval.\nDetails follow.'
            expected='[KEN-1] asks for approval.'
            ;;
        wildcards)
            body=$'Check `src/*`,\n`dist/*`,\nand `dist/**/assets/**`. Details follow.'
            expected='Check `src/*`, `dist/*`, and `dist/**/assets/**`.'
            ;;
        literal-markers)
            body=$'Keep \\**escaped\\**, *single*, ***triple*** and **line\nwrap** before __approval__.'
            expected='Keep \**escaped\**, *single*, ***triple*** and **line wrap** before approval.'
            ;;
        long) body="$long_prefix internationalization details. Another sentence."; expected="$long_prefix…" ;;
    esac
    request=$(ask "title-$title_case" "$body" | jq -c --arg action "$action" 'del(.issue,.blocked_refs)
      | if $action == "" then . else .do = $action end')
    binding=$(adapter project <<<"$request")
    issue=$("$BASH" .agents/skills/linear/scripts/linear.sh issues get "$(jq -r '.issue_id' <<<"$binding")" --format raw)
    assert_eq "$title_case: new decision issue title" "$(jq -r '.issue.title' <<<"$issue")" "$expected"
done

OWNER_ASK_FIXTURE="$TMP_ROOT/pictures.db"
fixture init
picture_projection
picture_throughput
