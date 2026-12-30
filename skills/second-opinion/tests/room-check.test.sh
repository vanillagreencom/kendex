#!/usr/bin/env bash
# Room checks: a target with SECOND_OPINION_<NAME>_ROOM_CMD can run when
# that command exits 0 or 6 (paced), under the NAME=value env
# prefix the check printed, the account it judged. A walled or unmeasured
# target is skipped with its reason and the walk goes on, so a Copilot entry
# stands in for a walled codex and codex is taken again once its check reads
# room. A check is spent only on a target every other rule would take (the
# `a target whose CLI is missing` row is the control for that check running
# last, after the CLI lookup right before it), runs
# from the project root with stdin closed, and a stdout line that is no
# assignment skips the target rather than reaching its environment. One table,
# a row per scenario; each row also renders the account every lane stub ran
# under and how often each room check ran. A refusing check's stderr is passed
# through whole: the unmeasured row's stub prints two lines and both appear.
# shellcheck source=lib/roster-world.bash
. "$(dirname "${BASH_SOURCE[0]}")/lib/roster-world.bash"

# A Claude session whose roster names claude, codex and a Copilot entry on an
# OpenAI model, the lanes stubbed, one opinion.
DEFAULTS="ps:none current:claude models:claude+codex+copilot count:1 cmd:claude=claude cmd:codex=codex cmd:copilot=extra model:copilot=gpt-6.1-sol"

OWN="pass/b=-/s=-/cov=null/req=1/sel=1/lanes=-/dedupe=-/head=head/union=null"
NONE="calls=claude:0,codex:0,extra:0 art=- files=-"

# label|world|command|rc|out|err|calls art files seat rooms
ROWS="
a walled codex seat is skipped with its reason and the Copilot entry reviews on the account its check picked|room:codex=walled room:copilot=room|review|0|<out>|same:claude:claude roomsaid:codex:walled roomrefused:codex:CODEX:3 room:copilot:COPILOT:copilot-seat single:copilot:review:claude written|calls=claude:0,codex:0,extra:1 art=external-copilot/$OWN files=out seat=claude:none,codex:none,extra:copilot-seat rooms=codex:1,copilot:1
codex is taken again once its seat reads room, on the seat its check picked, and the Copilot check is never spent|room:codex=room room:copilot=room|review|0|<out>|same:claude:claude room:codex:CODEX:codex-seat single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out seat=claude:none,codex:codex-seat,extra:none rooms=codex:1
an unmeasured seat is skipped the same way|room:codex=unmeasured room:copilot=room|review|0|<out>|same:claude:claude roomsaid:codex:unmeasured roomsaid:codex:detail roomrefused:codex:CODEX:5 room:copilot:COPILOT:copilot-seat single:copilot:review:claude written|calls=claude:0,codex:0,extra:1 art=external-copilot/$OWN files=out seat=claude:none,codex:none,extra:copilot-seat rooms=codex:1,copilot:1
every account walled refuses naming each, with no availability verdict|room:codex=walled room:copilot=walled|review|1|-|same:claude:claude roomsaid:codex:walled roomrefused:codex:CODEX:3 roomsaid:copilot:walled roomrefused:copilot:COPILOT:3 refused:claude:3|$NONE seat=claude:none,codex:none,extra:none rooms=codex:1,copilot:1
a check printing a record rather than a prefix skips its target: the record never reaches an environment|room:codex=json room:copilot=room|review|0|<out>|same:claude:claude noassign:codex:CODEX room:copilot:COPILOT:copilot-seat single:copilot:review:claude written|calls=claude:0,codex:0,extra:1 art=external-copilot/$OWN files=out seat=claude:none,codex:none,extra:copilot-seat rooms=codex:1,copilot:1
a check that exits 0 printing nothing is room on the target's own account|room:codex=bare|review|0|<out>|same:claude:claude room:codex:CODEX:- single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out seat=claude:none,codex:-,extra:none rooms=codex:1
a target with no check keeps today's behaviour|-|review|0|<out>|same:claude:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out seat=claude:none,codex:-,extra:none rooms=-
a target skipped for the session's model never spends its check|room:claude=room|review|0|<out>|same:claude:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out seat=claude:none,codex:-,extra:none rooms=-
a target whose CLI is missing never spends its check, and the next entry is taken on its own|cmd:codex=missing room:codex=room room:copilot=room|review|0|<out>|same:claude:claude nocli:codex:CODEX room:copilot:COPILOT:copilot-seat single:copilot:review:claude written|calls=claude:0,codex:0,extra:1 art=external-copilot/$OWN files=out seat=claude:none,codex:none,extra:copilot-seat rooms=copilot:1
a target whose model is already selected never spends its check|count:2 current:none models:codex+copilot room:codex=room room:copilot=room|review|0|<out>|room:codex:CODEX:codex-seat multi:codex:none selected:copilot:codex union:1|calls=claude:0,codex:1,extra:0 art=external-union(codex)/pass/b=-/s=-/cov=degraded/req=2/sel=1/lanes=codex:ok/dedupe=0/0/0/0/head=head/union=true files=out,out.codex seat=claude:none,codex:codex-seat,extra:none rooms=codex:2
a forced target is held to its check too|room:codex=walled|review --target codex|1|-|roomsaid:codex:walled roomrefused:codex:CODEX:3 refused:claude:1|$NONE seat=claude:none,codex:none,extra:none rooms=codex:1
detect names the target the room checks leave|room:codex=walled room:copilot=room|detect|0|copilot|same:claude:claude roomsaid:codex:walled roomrefused:codex:CODEX:3 room:copilot:COPILOT:copilot-seat|$NONE seat=claude:none,codex:none,extra:none rooms=codex:1,copilot:1
quick runs on the account its check picked|room:codex=room|quick|0|answer:external-codex|same:claude:claude room:codex:CODEX:codex-seat single:codex:quick:claude|calls=claude:0,codex:1,extra:0 art=- files=- seat=claude:none,codex:codex-seat,extra:none rooms=codex:1
a relative check resolves against the project root, not the caller's directory|room-rel:codex=room|review|0|<out>|same:claude:claude room:codex:CODEX:codex-seat single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out seat=claude:none,codex:codex-seat,extra:none rooms=codex:1
a check that drains its stdin takes none of the roster entries still to walk|count:2 current:none models:codex+claude room:codex=drain|review|0|<out>|room:codex:CODEX:codex-seat multi:codex+claude:none union:2|calls=claude:1,codex:1,extra:0 art=external-union(codex+claude)/pass/b=-/s=-/cov=full/req=2/sel=2/lanes=codex:ok,claude:ok/dedupe=0/0/0/0/head=head/union=true files=out,out.claude,out.codex seat=claude:-,codex:codex-seat,extra:none rooms=codex:2
a multi-lane review runs each lane on its own account: the lane re-judges its room before it runs|count:2 current:none models:codex+claude room:codex=room|review|0|<out>|room:codex:CODEX:codex-seat multi:codex+claude:none union:2|calls=claude:1,codex:1,extra:0 art=external-union(codex+claude)/pass/b=-/s=-/cov=full/req=2/sel=2/lanes=codex:ok,claude:ok/dedupe=0/0/0/0/head=head/union=true files=out,out.claude,out.codex seat=claude:-,codex:codex-seat,extra:none rooms=codex:2
"

run_table "room checks" "$DEFAULTS" "$ROWS" room_state

echo "=== paced room checks in a multi-lane review ==="
while IFS='|' read -r scenario copilot_model attempts seats; do
  # shellcheck disable=SC2086 # DEFAULTS is a word list
  build "paced-$scenario" $DEFAULTS current:none models:copilot+codex+claude count:3 \
    "model:copilot=$copilot_model" room:copilot=room room:codex=room room:claude=room
  printf 'exit 6\n' >>"$ROW/bin/room-room-copilot"
  got="$(run review)"
  assert_eq "${got%% *}" rc=0 "$scenario: review succeeds"
  assert_eq "$(jq -r '.qa_metadata.attempts | map(.name) | join(",")' "$ROW/out/out.json")" "$attempts" \
    "$scenario: review attempt order"
  assert_eq "$(room_state)" "$seats" "$scenario: selected accounts and room checks"
done <<'ROWS'
ordinary-before-paced|third-party-model|codex,claude,copilot|seat=claude:claude-seat,codex:codex-seat,extra:copilot-seat rooms=claude:2,codex:2,copilot:2
ordinary-alias-of-paced|gpt-6.2-sol|codex,claude|seat=claude:claude-seat,codex:codex-seat,extra:none rooms=claude:2,codex:2,copilot:1
ROWS

echo "=== room changes between selection and launch ==="
while IFS='|' read -r scenario world final_room expected_rc expected_metadata seats; do
  # shellcheck disable=SC2086 # DEFAULTS and world are word lists
  build "paced-recheck-$scenario" $DEFAULTS current:none count:2 model:copilot=third-party-model $world
  W_ENV+=("SECOND_OPINION_COPILOT_ROOM_CMD=$ROW/bin/changing-room")
  cat >"$ROW/bin/changing-room" <<SH
#!/usr/bin/env bash
set -euo pipefail
checks=0
if [[ -f "$ROW/rooms-copilot" ]]; then checks=\$(cat "$ROW/rooms-copilot"); fi
checks=\$((checks + 1))
printf '%s\n' "\$checks" >"$ROW/rooms-copilot"
if [[ "\$checks" -eq 3 && "$final_room" == walled ]]; then
  echo 'room-check copilot: walled' >&2
  exit 3
fi
printf 'SO_TEST_SEAT=copilot-check-%s\n' "\$checks"
if [[ "\$checks" -gt 1 ]]; then exit 6; fi
SH
  chmod +x "$ROW/bin/changing-room"
  got="$(run review)"
  assert_eq "${got%% *}" "rc=$expected_rc" "$scenario: review exit"
  if [[ "$expected_rc" -eq 0 ]]; then
    record="$(cat "$ROW/out/out.json")"
  else
    record="$(sed -n '/^{$/,/^}$/p' "$ROW/stderr")"
  fi
  if [[ "$expected_rc" -eq 5 ]]; then
    assert_eq "$(files)" "-" "$scenario: no review artifact or CLI sidecar"
  fi
  if [[ "$final_room" == walled ]]; then
    assert_eq "$(grep -Fxc '[copilot] room-check copilot: walled' "$ROW/stderr" || :)" 1 \
      "$scenario: the caller receives the refused check's reason"
  fi
  actual="$(jq -r '(.qa_metadata // .) |
    [.coverage // "-", .selected_count // "-",
     (.lanes | map(.target + ":" + .status + (if .exit_code then ":\(.exit_code)" else "" end)) | join(",")),
     (.attempts | map(.name) | join(","))] | join("/")' <<<"$record")"
  assert_eq "$actual" "$expected_metadata" "$scenario: lane and CLI attempt metadata"
  assert_eq "$(room_state)" "$seats" "$scenario: room checks and accounts actually used"
done <<'ROWS'
later-ordinary|models:codex+copilot+claude room:claude=room|paced|0|full/2/codex:ok,claude:ok/codex,claude|seat=claude:claude-seat,codex:-,extra:none rooms=claude:2,copilot:2
fallback-runs|models:codex+copilot+claude room:claude=walled|paced|0|full/2/codex:ok,copilot:ok/codex,copilot|seat=claude:none,codex:-,extra:copilot-check-3 rooms=claude:1,copilot:3
fallback-refuses|models:codex+copilot|walled|0|degraded/1/codex:ok,copilot:failed:5/codex|seat=claude:none,codex:-,extra:none rooms=copilot:3
no-launch|models:copilot|walled|5|-/-/copilot:failed:5/|seat=claude:none,codex:none,extra:none rooms=copilot:3
malformed-answer|models:copilot extra:junk|paced|4|-/-/copilot:failed:1/copilot,copilot|seat=claude:none,codex:none,extra:copilot-check-3 rooms=copilot:3
ROWS

# The stock claude and codex commands' own check: agent-runtime's account pick
# for kendex's standard model of the harness, taken where orch is installed in
# the project and AGENT_RUNTIME_ACCOUNT_DIRS names accounts, the command then
# running on the account it names. agent-runtime is stubbed here and real below.
STOCK_DEFAULTS="ps:none current:claude models:claude+codex count:1 bin:claude bin:codex orch:installed accounts:listed runtime:room tier:class"
CLAUDE_PICK="accounts pick --env --max-pct 100 --harness claude --native-model opus"
CODEX_PICK="accounts pick --env --max-pct 100 --harness codex --native-model gpt-6.2-sol --binding-floor"
CODEX_TAKEN="calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out"
NEXT="my-model+codex cmd:my-model=extra model:my-model=deepseek"
NEXT_TAKEN="calls=claude:0,codex:0,extra:1 art=external-my-model/$OWN files=out"
# Each pick's argv, `;`-joined, the account each built-in lane ran under, and
# the model flag each built-in command carried.
stock_cli_state() {
  local f seats="" models=""
  for f in claude codex; do
    seats="$seats,$f:$(cat "$ROW/seat-$f" 2>/dev/null || printf 'none')"
    [[ -e "$ROW/argv-$f" ]] || continue
    models="$models,$f:$(sed -n -e '/^--model$/{n;p;}' -e '/^-m$/{n;p;}' "$ROW/argv-$f" | paste -s -d ' ' -)"
  done
  printf 'runtime=%s seat=%s model=%s' "$(paste -s -d ';' "$ROW/runtime-argv" 2>/dev/null || printf -- '-')" \
    "${seats#,}" "${models:+${models#,}}"
  [[ -n "$models" ]] || printf -- '-'
}

# label|world|command|rc|out|err|calls art files runtime seat model
STOCK_ROWS="
a Claude session's codex review runs on the account the pick names for kendex's standard Codex model|-|review|0|<out>|same:claude:claude stockroom:codex:CODEX:runtime-seat single:codex:review:claude written|$CODEX_TAKEN runtime=$CODEX_PICK seat=claude:none,codex:runtime-seat model=codex:gpt-6.2-sol
a Codex session's claude review likewise, its pick naming the class's Claude model|current:codex|review|0|<out>|stockroom:claude:CLAUDE:runtime-seat single:claude:review:codex written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out runtime=$CLAUDE_PICK seat=claude:runtime-seat,codex:none model=claude:opus
without orch in the project the built-in entries keep no check and run on the account they inherit|orch:none|review|0|<out>|same:claude:claude single:codex:review:claude written|$CODEX_TAKEN runtime=- seat=claude:none,codex:- model=codex:gpt-6.2-sol
with orch installed and AGENT_RUNTIME_ACCOUNT_DIRS unset the pick has no account to choose among, so no check|accounts:unset|review|0|<out>|same:claude:claude single:codex:review:claude written|$CODEX_TAKEN runtime=- seat=claude:none,codex:- model=codex:gpt-6.2-sol
with orch installed and agent-runtime not, the check is unavailable, never room, and the next entry reviews|runtime:none models:claude+codex+$NEXT|review|0|<out>|same:claude:claude stockroomunavail:codex:CODEX single:my-model:review:claude written|$NEXT_TAKEN runtime=- seat=claude:none,codex:none model=-
every account walled refuses the entry and the next reviews|runtime:walled models:claude+codex+$NEXT|review|0|<out>|same:claude:claude roomsaid:runtime:walled stockroomrefused:codex:CODEX:3 single:my-model:review:claude written|$NEXT_TAKEN runtime=$CODEX_PICK seat=claude:none,codex:none model=-
a configured command replaces the built-in model and check|cmd:codex=codex|review|0|<out>|same:claude:claude single:codex:review:claude written|$CODEX_TAKEN runtime=- seat=claude:none,codex:- model=-
a room check set empty is no check|marker:SECOND_OPINION_CODEX_ROOM_CMD=|review|0|<out>|same:claude:claude single:codex:review:claude written|$CODEX_TAKEN runtime=- seat=claude:none,codex:- model=codex:gpt-6.2-sol
an unresolved class leaves the harness default, said once, and a pick naming no model|tier:none|review|0|<out>|same:claude:claude unresolved:codex stockroom:codex:CODEX:runtime-seat single:codex:review:claude written|$CODEX_TAKEN runtime=accounts pick --env --max-pct 100 --harness codex --binding-floor seat=claude:none,codex:runtime-seat model=codex:
a global install has no project, so no check, though orch and agent-runtime sit under the working directory|install:global|review|0|<out>|same:claude:claude single:codex:review:claude written|$CODEX_TAKEN runtime=- seat=claude:none,codex:- model=codex:gpt-6.2-sol
a forced target is held to the built-in check too|runtime:walled|review --target codex|1|-|roomsaid:runtime:walled stockroomrefused:codex:CODEX:3 refused:claude:1|$NONE runtime=$CODEX_PICK seat=claude:none,codex:none model=-
the stock Pi Copilot pick carries the same 100 percent bound|models:claude+pi-copilot-gpt pi:stub|review|0|<out>|same:claude:claude stockroom:pi-copilot-gpt:PI_COPILOT_GPT:runtime-seat single:pi-copilot-gpt:review:claude written|calls=claude:0,codex:0,extra:1 art=external-pi-copilot-gpt/$OWN files=out runtime=accounts pick --env --max-pct 100 --harness pi --native-model github-copilot/gpt-6.2-sol seat=claude:none,codex:none model=-
"

run_table "stock claude and codex room checks" "$STOCK_DEFAULTS" "$STOCK_ROWS" stock_cli_state

echo "=== picked lane attempt identity ==="
CLAUDE_OVERRIDE_NAMES=(CLAUDE_CODE_USE_BEDROCK CLAUDE_CODE_USE_VERTEX CLAUDE_CODE_USE_FOUNDRY
  CLAUDE_CODE_USE_ANTHROPIC_AWS CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD CLAUDE_CODE_USE_MANTLE
  ANTHROPIC_AUTH_TOKEN ANTHROPIC_API_KEY CLAUDE_CODE_OAUTH_TOKEN ANTHROPIC_PROFILE
  ANTHROPIC_FEDERATION_RULE_ID ANTHROPIC_ORGANIZATION_ID ANTHROPIC_BASE_URL)
while IFS='|' read -r reviewer current account_var model flag outcome context; do
  # shellcheck disable=SC2086 # STOCK_DEFAULTS is a word list
  build "lane-$reviewer-$outcome-$context" $STOCK_DEFAULTS "current:$current"
  if [[ "$outcome" == fallback || "$context" == empty || "$context" == readonly ]]; then
    W_ENV+=("SECOND_OPINION_MODELS=claude codex my-model" "SECOND_OPINION_MY_MODEL_CMD=$ROW/bin/lane-extra" "SECOND_OPINION_MY_MODEL_MODEL=deepseek")
  fi
  [[ "$outcome" == answered ]] || W_ENV+=("SO_TEST_EXIT_$reviewer=7")
  mkdir -p "$PROJ/.git/lane-mail" "$ROW/.picked-$reviewer"
  W_ENV+=("AGENT_RUNTIME_ACCOUNT_DIRS=$ROW/.picked-$reviewer")
  # The lane must use the stock pick even when its room setting is empty.
  if [[ "$context" != outside ]]; then
    printf '%s\n' "$PROJ" >"$PROJ/.git/lane-mail/ken-1"
    W_ENV+=("$(so_var "$reviewer" ROOM_CMD)=")
  fi
  if [[ "$reviewer" == claude ]]; then
    for name in "${CLAUDE_OVERRIDE_NAMES[@]}"; do
      [[ "$context" != empty || "$name" != CLAUDE_CODE_OAUTH_TOKEN ]] || continue
      W_ENV+=("$name=fixture-override-sentinel")
    done
  fi
  if [[ "$context" == readonly ]]; then
    printf 'readonly ANTHROPIC_API_KEY\n' >"$ROW/readonly-env"
    W_ENV+=("BASH_ENV=$ROW/readonly-env")
  fi
  # Both stub processes record presence of names alone, never credential values.
  # A directory pick must clear the inherited token at launch.
  cat >"$ROW/bin/override-names" <<SH
#!$BASH
for name in ${CLAUDE_OVERRIDE_NAMES[*]}; do
  [[ -z "\${!name+x}" ]] || printf '%s\n' "\$name"
done
SH
  chmod +x "$ROW/bin/override-names"
  cat >"$PROJ/.agents/skills/agent-runtime/scripts/agent-runtime" <<SH
#!/usr/bin/env bash
printf '%s\n' "\$*" >>"$ROW/runtime-argv"
"$ROW/bin/override-names" >"$ROW/picker-overrides"
if [[ "$context" == empty || "$context" == outside ]]; then exit 0; fi
printf '%s=%s\n' "$account_var" "$ROW/.picked-$reviewer"
SH
  cat >"$ROW/bin/$reviewer" <<SH
#!/usr/bin/env bash
printf '%s\n' "\$@" >"$ROW/argv-$reviewer"
printf '%s\n' "\${$account_var:-}" >"$ROW/actual-account"
"$ROW/bin/override-names" >"$ROW/launch-overrides"
exec "$ROW/bin/lane-$reviewer" "\$@"
SH
  chmod +x "$ROW/bin/$reviewer"
  got="$(run review)"
  expected_rc=0 cause=answered artifact_file="$ROW/out/out.json"
  if [[ "$outcome" != answered ]]; then cause=exit-7; fi
  if [[ "$outcome" == terminal ]]; then expected_rc=5; artifact_file="$artifact_file.failed.json"; fi
  assert_eq "${got%% *}" "rc=$expected_rc" "$reviewer/$outcome: review result"
  if [[ "$reviewer" == claude ]]; then
    assert_eq "$(grep -lF 'fixture-override-sentinel' "$ROW/stdout" "$ROW/stderr" "$artifact_file" || :)" "" "$reviewer/$context: credential values stay out of records"
  fi
  pick="$CLAUDE_PICK"
  [[ "$reviewer" != codex ]] || pick="$CODEX_PICK"
  if [[ "$context" == readonly ]]; then
    assert_eq "$(test -e "$ROW/runtime-argv" && printf picked || printf absent)" absent "a failed clear never reaches the picker"
    assert_eq "$(count claude):$(count extra)" 0:1 "a failed clear skips Claude"
    assert_eq "$(grep -c 'phase=picker action=clear-failed' "$ROW/stderr" || :)" 1 "the failed clear records its cause"
    continue
  fi
  assert_eq "$(cat "$ROW/runtime-argv")" "$pick" "$reviewer: picker judges the review model"
  if [[ "$context" == empty ]]; then
    assert_eq "$(cat "$ROW/picker-overrides")" "" "the picker receives no overriding credentials"
    assert_eq "$(count claude):$(count extra)" 0:1 "an empty successful pick skips Claude"
    assert_eq "$(grep -c 'lane account pick returned no CLAUDE_CONFIG_DIR directory' "$ROW/stderr" || :)" 1 "the empty pick records its cause"
    continue
  fi
  expected_dir="$ROW/.picked-$reviewer" expected_basename=".picked-$reviewer"
  if [[ "$context" == outside ]]; then expected_dir="" expected_basename=""; fi
  assert_eq "$(cat "$ROW/actual-account")" "$expected_dir" "$reviewer/$context: CLI uses its expected account directory"
  if [[ "$reviewer" == claude ]]; then
    picker_overrides=CLAUDE_CODE_OAUTH_TOKEN launch_overrides=""
    if [[ "$context" == outside ]]; then
      picker_overrides="$(printf '%s\n' "${CLAUDE_OVERRIDE_NAMES[@]}")"
      launch_overrides="$picker_overrides"
    fi
    assert_eq "$(cat "$ROW/picker-overrides")" "$picker_overrides" "$reviewer/$context: picker override names"
    assert_eq "$(cat "$ROW/launch-overrides")" "$launch_overrides" "$reviewer/$context: launch override names"
    expected_clear_count=2
    [[ "$context" != outside ]] || expected_clear_count=0
    assert_eq "$(grep -c 'claude-stored-login-env.*action=cleared' "$ROW/stderr" || :)" "$expected_clear_count" "$reviewer/$context: stored-login action recorded"
  fi
  assert_eq "$(sed -n "/^$flag\$/{n;p;}" "$ROW/argv-$reviewer")" "$model" "$reviewer: CLI runs the picked model"
  expected_attempts="$reviewer:$expected_basename:$model:$cause"
  [[ "$outcome" != fallback ]] || expected_attempts="$expected_attempts"$'\nmy-model:::answered'
  assert_eq "$(jq -r '(.qa_metadata.attempts // .attempts)[] | [.name,.account,.model,.cause] | join(":")' "$artifact_file")" \
    "$expected_attempts" "$reviewer/$outcome: attempts keep the picked account, selector and cause"
done <<'ROWS'
claude|codex|CLAUDE_CONFIG_DIR|opus|--model|answered|lane
claude|codex|CLAUDE_CONFIG_DIR|opus|--model|fallback|lane
claude|codex|CLAUDE_CONFIG_DIR|opus|--model|terminal|lane
claude|codex|CLAUDE_CONFIG_DIR|opus|--model|answered|outside
claude|codex|CLAUDE_CONFIG_DIR|opus|--model|answered|empty
claude|codex|CLAUDE_CONFIG_DIR|opus|--model|answered|readonly
codex|claude|CODEX_HOME|gpt-6.2-sol|-m|answered|lane
codex|claude|CODEX_HOME|gpt-6.2-sol|-m|fallback|lane
codex|claude|CODEX_HOME|gpt-6.2-sol|-m|terminal|lane
ROWS

# Must-fail control: with the built-in check's branch cut in a disposable copy,
# the first stock row's codex runs on no picked account.
# shellcheck disable=SC2086 # STOCK_DEFAULTS is a word list
build stock-check-control $STOCK_DEFAULTS
mutate_script "$SO" '  elif harness=$(stock_harness "$t") &&' '  elif false && harness=$(stock_harness "$t") &&'
got="$(run review) $(stock_cli_state)"
assert_eq "$([[ "$got" == *"runtime=$CODEX_PICK seat=claude:none,codex:runtime-seat"* ]] && printf green || printf red)" red \
  "control: with the built-in check cut, codex runs on no picked account"

# Under a forced target the caller's stdin reaches the check, and a prompt piped
# there is still whole when the check has run, even one that drains its stdin.
echo "=== a room check never reads the prompt ==="
# shellcheck disable=SC2086 # DEFAULTS is a word list
build stdin $DEFAULTS room:codex=drain
rc=0
printf 'is this safe?\n' | (cd "$TMP_ROOT" && env PATH="$ROW/bin:$PATH" "${W_ENV[@]}" "$SO" quick --target codex --cwd "$WORK" >"$ROW/stdout" 2>"$ROW/stderr") || rc=$?
assert_eq "$rc" 0 "a quick prompt piped on stdin reaches the target after a check that drains stdin"
assert_eq "$(count codex):$(cat "$ROW/seat-codex" 2>/dev/null || printf none)" 1:codex-seat "the target ran once, on the seat the check picked"

# Exercise the fleet command with the built runtime's chooser, which these
# rows need set up. Only the usage endpoint, the runtime's measured `curl`
# fixture answering by the token a request carries, and the review CLI are
# fixtures; account selection and prefix delivery run in production. The CLI
# records its actual account in its review metadata. A pick naming a model has
# kendex classify it.
# shellcheck source=../../orch/tests/lib/tier-model-path.sh
. "$SKILL_DIR/../orch/tests/lib/tier-model-path.sh"
USAGE_CURL="$SKILL_DIR/../agent-runtime/tests/rust/fixtures/usage-curl/curl"
# A row's run clears its environment, so the built runtime's cache, the one
# the set-up fills for this checkout's sources, is handed to it by name.
RUNTIME_CACHE="$(bash -c '. "$1"; agent_runtime_cache' _ "$SKILL_DIR/../agent-runtime/scripts/lib/key.sh")" \
  || { echo "room-check: runtime-cache=unresolved" >&2; exit 1; }
# claude_account HOME NAME WEEKLY_PCT — a Claude config dir HOME/.NAME whose
# credentials hold token-NAME, an hour from expiry, and that token's usage
# answer at WEEKLY_PCT of the week, under USAGE.
claude_account() {
  mkdir -p "$1/.$2"
  jq -n --arg at "token-$2" --argjson exp "$((($(date +%s) + 3600) * 1000))" \
    '{claudeAiOauth: {accessToken: $at, refreshToken: "refresh", expiresAt: $exp, subscriptionType: "max"}}' \
    > "$1/.$2/.credentials.json"
  jq -n --argjson w "$3" '{five_hour: {utilization: 0, resets_at: "2099-08-01T06:00:00Z"},
    seven_day: {utilization: $w, resets_at: "2099-08-01T06:00:00Z"},
    limits: [{kind: "weekly_scoped", percent: 0, resets_at: "2099-08-01T06:00:00Z",
      scope: {model: {display_name: "Opus"}}}]}' > "$USAGE/token-$2.usage.json"
}
# The built-in Claude command and its built-in check, with orch installed in
# the project, the runtime real and only the review CLI and kendex's class
# answer stubbed: the pick is the one the package runs, not a setting.
# label|second account weekly usage|orch installed|AGENT_RUNTIME_ACCOUNT_DIRS|reviewer|account
CLAUDE_ROWS='
Claude chooses an account at 96 percent after the first reaches its weekly wall|96|yes|listed|claude|second
Claude account metadata survives collection with another opinion|20|union|listed|claude,my-model|second
control: without orch the review stays on the walled account it inherits|20|no|listed|claude|first
with orch installed and no account listed the review runs on the account it inherits|20|yes|unset|claude|first
Claude pool exhaustion selects the next cross-model reviewer|100|yes|listed|my-model|none
a walled granted Claude account skips to the next reviewer when another listed account is outside the view|20|yes|projected|my-model|none
'
claude_row=0
while IFS='|' read -r label weekly checked listed reviewer account; do
  [[ -n "$label" ]] || continue
  claude_row=$((claude_row + 1))
  orch=installed
  [[ "$checked" != no ]] || orch=none
  build "claude-pool-$claude_row" ps:none current:codex models:claude+codex+my-model count:1 \
    bin:claude "orch:$orch" tier:class cmd:codex=codex cmd:my-model=extra model:my-model=deepseek claude:parse extra:parse
  H="$ROW/home"
  USAGE="$ROW/usage"
  mkdir -p "$USAGE" "$PROJ/.agents/skills"
  ln -s "$SKILL_DIR/../agent-runtime" "$PROJ/.agents/skills/agent-runtime"
  ln -s "$USAGE_CURL" "$ROW/bin/curl"
  claude_account "$H" firstclaude 100
  claude_account "$H" secondclaude "$weekly"
  # Keep the stub's stdin and invocation accounting while its response names
  # the CLAUDE_CONFIG_DIR passed to the process, not the expected selection.
  mv "$ROW/bin/lane-claude" "$ROW/bin/claude-response"
  cat > "$ROW/bin/lane-claude" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
"${0%/*}/claude-response" | jq --arg account "$CLAUDE_CONFIG_DIR" '.qa_metadata.account = $account'
SH
  chmod +x "$ROW/bin/lane-claude"
  W_ENV+=("USAGE_FIXTURE_DIR=$USAGE" "AGENT_RUNTIME_ACCOUNT_STATE_DIR=$ROW/state"
    "CLAUDE_CONFIG_DIR=$H/.firstclaude" "AGENT_RUNTIME_CACHE=$RUNTIME_CACHE")
  [[ "$listed" == unset ]] || W_ENV+=("AGENT_RUNTIME_ACCOUNT_DIRS=$H/.firstclaude:$H/.secondclaude")
  if [[ "$listed" == projected ]]; then
    # The other listed account wins outside the view. Leave its path in
    # the list when simulating the worker's one-account projection.
    control="$(run review)"
    assert_eq "${control%% *}" rc=0 "$label: outside control succeeds"
    assert_eq "$(jq -r '.qa_metadata.attempts[0].account' "$ROW/out/out.json")" .secondclaude \
      "$label: outside control chooses the other listed account"
    mv "$H/.secondclaude" "$ROW/outside-claude-seat"
    mv "$ROW/out/out.json" "$ROW/outside-claude-review.json"
    mv "$ROW/count-claude" "$ROW/outside-claude-count"
  fi
  [[ "$checked" != union ]] || W_ENV+=("SECOND_OPINION_COUNT=2")
  got="$(run review)"
  assert_eq "${got%% *}" rc=0 "$label: review completes"
  assert_eq "$(jq -r '.qa_metadata.attempts | map(.name) | join(",")' "$ROW/out/out.json")" "$reviewer" "$label: artifact names the executed reviewer"
  actual_account="$(jq -r '.qa_metadata.attempts | map(select(.name == "claude") | .account // "none") | if length == 0 then "none" else join(",") end' "$ROW/out/out.json")"
  expected_account=none
  [[ "$account" == none ]] || expected_account=".${account}claude"
  assert_eq "$actual_account" "$expected_account" "$label: production attempt names the selected account"
  cli_artifact="$ROW/out/out.json"
  [[ "$checked" != union ]] || cli_artifact="${cli_artifact}.claude.json"
  cli_account="$(jq -r '.qa_metadata.account // "none"' "$cli_artifact")"
  expected_cli_account=none
  [[ "$account" == none ]] || expected_cli_account="$H/.${account}claude"
  assert_eq "$cli_account" "$expected_cli_account" "$label: the CLI uses the selected configuration directory"
  assert_eq "$(jq '[.blockers[]] | length > 0' "$ROW/out/out.json")" true "$label: the artifact retains findings"
  if [[ "$checked" == no ]]; then
    assert_eq "$([[ "$actual_account" != .secondclaude ]] && printf red || printf green)" red "control: the account-selection assertion turns red without orch's built-in check"
  elif [[ "$account" == none ]]; then
    assert_eq "$(count claude)" 0 "$label: the refused Claude CLI never runs"
    # This selection diagnostic is the room-check caller's program-readable
    # classification; the existing room table also checks its full record.
    assert_eq "$(grep -c 'skipping claude: room check refused' "$ROW/stderr")" 1 "$label: selection records the room refusal"
  fi
  if [[ "$listed" == projected ]]; then
    got="$(run 'review --target claude')"
    assert_eq "${got%% *}" rc=1 "$label: with no fallback the review is unavailable"
    assert_eq "$(count claude)" 0 "$label: the unavailable review never runs Claude"
  fi
done <<<"$CLAUDE_ROWS"

# Fleet's login-shell exports give the inherited token an account identity
# even without a config directory or on-disk credentials for that login.
# label|measured account|host verdict|headroom|host max|local max|excluded alias|claude:extra calls|picker stderr|context
TOKEN_UNJUDGED='unjudged harness=claude exit=1 cause=claude-oauth-token-room-unmeasured'
TOKEN_ROWS="
the inherited token's room reading launches Claude|firstclaude|room|10.5|95|90||1:0|
an excluded token's matching room reading leaves Claude unavailable|firstclaude|room|10.5|95|90|firstclaude|0:1|excluded harness=claude exit=3
the stock bound admits a host-approved token at the local setting's ceiling|firstclaude|room|10|95|90||1:0|
a host wall refuses above its ceiling even with a looser local ceiling|firstclaude|walled|4|95|100||0:1|walled harness=claude exit=3
an unmeasured host reading refuses Claude|firstclaude|unmeasured|null|95|95||0:1|unmeasured harness=claude exit=5
a different account's reading leaves the inherited token unjudged|secondclaude|room|50|95|95||0:1|$TOKEN_UNJUDGED
the token alone leaves its room unjudged|-|-|-|-|95||0:1|$TOKEN_UNJUDGED
a lane uses its seeded token|firstclaude|room|10.5|95|90||1:0||lane
a lane refuses an unmatched inherited token|secondclaude|room|50|95|95||0:1|$TOKEN_UNJUDGED|lane
"
token_row=0
while IFS='|' read -r label account verdict headroom host_max local_max excluded calls diagnostic context; do
  [[ -n "$label" ]] || continue
  token_row=$((token_row + 1))
  build "claude-token-$token_row" ps:none current:codex models:claude+codex+my-model count:1 \
    bin:claude orch:installed tier:class cmd:codex=codex cmd:my-model=extra model:my-model=deepseek claude:parse extra:parse
  H="$ROW/home"
  mkdir -p "$H/.firstclaude" "$H/.secondclaude" "$PROJ/.agents/skills"
  printf '[env]\nAGENT_RUNTIME_ACCOUNT_DIRS = "%s:%s"\n' "$H/.firstclaude" "$H/.secondclaude" > "$PROJ/kendex.settings.toml"
  ln -s "$SKILL_DIR/../agent-runtime" "$PROJ/.agents/skills/agent-runtime"
  if [[ "$context" == lane ]]; then
    mkdir -p "$PROJ/.git/lane-mail"
    printf '%s\n' "$PROJ" > "$PROJ/.git/lane-mail/ken-1"
    W_ENV+=("ANTHROPIC_API_KEY=fixture-override-sentinel")
  fi
  mv "$ROW/bin/lane-claude" "$ROW/bin/claude-response"
  cat > "$ROW/bin/lane-claude" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
: > "${0%/*}/claude-invoked"
[[ "${CLAUDE_CODE_OAUTH_TOKEN:-}" == fixture-ambient-claude-login ]]
[[ -z "${ANTHROPIC_API_KEY+x}" ]]
exec "${0%/*}/claude-response"
SH
  chmod +x "$ROW/bin/lane-claude"
  W_ENV+=("CLAUDE_CODE_OAUTH_TOKEN=fixture-ambient-claude-login" "CLAUDE_TOKEN_FIRSTCLAUDE=fixture-ambient-claude-login"
    "CLAUDE_TOKEN_SECONDCLAUDE=fixture-other-claude-login" "AGENT_RUNTIME_ACCOUNT_MAX_PCT=$local_max"
    "AGENT_RUNTIME_ACCOUNT_STATE_DIR=$ROW/state" "AGENT_RUNTIME_CACHE=$RUNTIME_CACHE")
  [[ -z "$excluded" ]] || W_ENV+=("AGENT_RUNTIME_ACCOUNT_EXCLUDE=$excluded")
  if [[ "$account" != - ]]; then
    reading="$(jq -cn --arg account "$account" --arg verdict "$verdict" --argjson headroom "$headroom" --argjson max "$host_max" \
      '{account:$account, verdict:$verdict, headroom_pct:$headroom, max_pct:$max,
        binding_bucket:(if $headroom == null then null else "weekly" end), binding_resets_at:null, read_at:"2026-11-24T15:37:00Z"}')"
    W_ENV+=("AGENT_RUNTIME_CLAUDE_TOKEN_ROOM=$reading")
  fi
  got="$(run review)"
  assert_eq "${got%% *}:$(count claude):$(count extra)" "rc=0:$calls" "$label: review invokes the expected CLI"
  assert_eq "$(test -f "$ROW/bin/claude-invoked" && printf 1 || printf 0)" "${calls%%:*}" "$label: Claude launch"
  assert_eq "$(sed -n 's/^agent-runtime: account-//p' "$ROW/stderr")" "$diagnostic" "$label: picker verdict"
done <<<"$TOKEN_ROWS"

# The stock Copilot entries' default room check with the real chooser, from a
# Claude session on a consumer roster naming them: the pool AGENT_RUNTIME_COPILOT_POOL states
# for a Pi root is what pick judges, and the root it picks is the Pi
# configuration the stock pi command runs on. Only pi is a fixture.
# label|pool used/granted|reviewer|Pi root the reviewer ran on
PI_ROWS='
GPT on Copilot reviews on the Pi root whose Copilot pool has room|10/100|pi-copilot-gpt|.pi-copilot
a Copilot pool at its grant is walled and codex reviews|100/100|codex|none
'
pi_row=0
while IFS='|' read -r label pool reviewer root; do
  [[ -n "$label" ]] || continue
  pi_row=$((pi_row + 1))
  build "pi-pool-$pi_row" ps:none current:claude models:claude+pi-copilot-gpt+codex count:1 cmd:claude=claude cmd:codex=codex pi:stub tier:class
  H="$ROW/home"
  mkdir -p "$H/.pi-copilot" "$PROJ/.agents/skills"
  ln -s "$SKILL_DIR/../agent-runtime" "$PROJ/.agents/skills/agent-runtime"
  printf '{}\n' > "$H/.pi-copilot/settings.json"
  printf '{}\n' > "$H/.pi-copilot/auth.json"
  W_ENV+=("AGENT_RUNTIME_COPILOT_POOL=$H/.pi-copilot=$pool" "AGENT_RUNTIME_ACCOUNT_STATE_DIR=$ROW/state" "AGENT_RUNTIME_CACHE=$RUNTIME_CACHE")
  got="$(run review)"
  assert_eq "${got%% *}" rc=0 "$label: review completes"
  assert_eq "$(jq -r '.qa_metadata.attempts | map(.name) | join(",")' "$ROW/out/out.json")" "$reviewer" "$label: artifact names the executed reviewer"
  expected_root=none
  [[ "$root" == none ]] || expected_root="$H/$root"
  assert_eq "$(cat "$ROW/pi-root" 2>/dev/null || printf none)" "$expected_root" "$label: pi runs on the Pi root the chooser picked"
done <<<"$PI_ROWS"
finish
