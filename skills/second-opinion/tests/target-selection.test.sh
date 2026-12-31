#!/usr/bin/env bash
# Target selection: every mode walks SECOND_OPINION_MODELS in priority order,
# takes a target when its declared model differs from this session's and its
# CLI resolves, never dispatches to the session's own model, and refuses naming
# every candidate when nothing eligible remains. A forced target skips the walk
# but not the exclusion; a declared identity the roster does not spell refuses
# ahead of the force; identities canonicalize (model ids, provider prefixes,
# padding); the count is validated only where it is read; a refusal names
# availability rather than identity when that is its only cause. One table, a
# row per scenario; the session's identity is declared in every row (the
# harness-identity suite covers detection). A second table holds the package
# roster and the stock Copilot entries a consumer roster names.
# shellcheck source=lib/roster-world.bash
. "$(dirname "${BASH_SOURCE[0]}")/lib/roster-world.bash"

# A row's world starts from these: no harness in the process tree, a session
# with no model, the two built-in lanes stubbed, one opinion.
DEFAULTS="ps:none current:none models:codex+claude count:1 cmd:claude=claude cmd:codex=codex"

# The lane's own artifact, as the single-lane path stamps it.
OWN="pass/b=-/s=-/cov=null/req=1/sel=1/lanes=-/dedupe=-/head=head/union=null"
NONE="calls=claude:0,codex:0,extra:0 art=- files=-"

# label|world|command|rc|out|err|calls art files
ROWS="
the default count is one opinion, the first eligible in priority order; none is the declared absence of a model, not a typo|-|review|0|<out>|single:codex:review:none written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
the session's own model is skipped and the next distinct model taken|current:codex|review|0|<out>|same:codex:codex single:claude:review:codex written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
a forced target equal to the session model is refused with no artifact and no CLI spend, naming what the roster would pick|current:claude target:claude count:2|review|1|-|same:claude:claude refused:claude:1 hint:claude:codex|$NONE
a --target flag refused the same way carries no settings hint|current:codex|review --target codex|1|-|same:codex:codex refused:codex:1|$NONE
a target's declared SECOND_OPINION_<NAME>_MODEL is what the guard compares: excluded from a session on that model|current:claude models:my-model+codex cmd:my-model=extra model:my-model=claude|review|0|<out>|same:my-model:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
control: the same target is eligible from a session on another model|current:codex models:my-model+codex cmd:my-model=extra model:my-model=claude|review|0|<out>|single:my-model:review:codex written|calls=claude:0,codex:0,extra:1 art=external-my-model/$OWN files=out
two roster entries with one declared model count as one opinion|models:claude+my-model+codex count:2 cmd:my-model=extra model:my-model=claude|review|0|<out>|multi:claude+codex:none selected:my-model:claude union:2|calls=claude:1,codex:1,extra:0 art=external-union(claude+codex)/pass/b=-/s=-/cov=full/req=2/sel=2/lanes=claude:ok,codex:ok/dedupe=0/0/0/0/head=head/union=true files=out,out.claude,out.codex
nothing eligible: refuse, naming the session model and every candidate with its reason, with no availability verdict|current:claude models:claude+my-model cmd:my-model=extra model:my-model=claude|review|1|-|same:claude:claude same:my-model:claude refused:claude:2|$NONE
quick mode is guarded too|current:codex models:codex|quick|1|-|same:codex:codex refused:codex:1|$NONE
control: quick takes the next eligible model and prints its answer|current:codex|quick|0|answer:external-claude|same:codex:codex single:claude:quick:codex|calls=claude:1,codex:0,extra:0 art=- files=-
detect prints the cross-model target|current:claude|detect|0|codex|-|$NONE
detect prints none and exits 1 when refusing|current:claude models:claude|detect|1|none|same:claude:claude refused:claude:1|$NONE
SECOND_OPINION_COUNT applies to review only: quick with COUNT=2 takes the single-target path|count:2|quick|0|answer:external-codex|single:codex:quick:none|calls=claude:0,codex:1,extra:0 art=- files=-
COUNT=0 is refused before any CLI|count:0|review|1|-|count-invalid|$NONE
COUNT=0 does not fail quick, which never reads it|count:0|quick|0|answer:external-codex|single:codex:quick:none|calls=claude:0,codex:1,extra:0 art=- files=-
a declared identity the roster does not spell refuses with no artifact|current:clade|review|1|-|unspelled:clade refused:clade:1|$NONE
naming the session model in the roster, with no command, makes it a known identity that is excluded|current:deepseek models:deepseek+codex+claude|review|0|<out>|same:deepseek:deepseek single:codex:review:deepseek written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a Claude model id normalizes to claude and is excluded|current:claude-opus-5 models:claude+codex|review|0|<out>|same:claude:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
an OpenAI model id normalizes to codex and is excluded|current:gpt-6.2-sol|review|0|<out>|same:codex:codex single:claude:review:codex written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
a bare Claude family name normalizes to claude|current:Opus models:claude+codex|review|0|<out>|same:claude:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a provider-qualified Anthropic id canonicalizes on its final component|current:anthropic/claude-opus-4 models:claude+codex|review|0|<out>|same:claude:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a provider-qualified OpenAI id likewise|current:openai/gpt-6.2-sol|review|0|<out>|same:codex:codex single:claude:review:codex written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
the openai-codex provider prefix likewise|current:openai-codex/gpt-6.2-sol|review|0|<out>|same:codex:codex single:claude:review:codex written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
a force does not carry a misspelled identity past the roster check|current:codxe|review --target codex|1|-|unspelled:codxe refused:codxe:1|$NONE
detect --target refuses an unspelled identity the same way|current:deepseek|detect --target codex|1|none|unspelled:deepseek refused:deepseek:1|$NONE
control: a spelled identity with a cross-model force dispatches to it|current:claude|review --target codex|0|<out>|single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
an identity refusal never advises about a settings-seeded force|current:codxe target:codex|review|1|-|unspelled:codxe refused:codxe:1|$NONE
a per-target identity with a leading space is still the same model|current:claude models:claude+codex model:claude=_claude|review|0|<out>|same:claude:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a non-canonical per-target identity padded on the right is still the same model|current:deepseek models:my-model+codex cmd:my-model=extra model:my-model=deepseek_|review|0|<out>|same:my-model:deepseek single:codex:review:deepseek written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a non-canonical session identity padded on the right resolves, not refuses|current:deepseek_ models:deepseek+codex+claude|review|0|<out>|same:deepseek:deepseek single:codex:review:deepseek written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a per-target identity padded on both sides likewise|current:claude models:claude+codex model:claude=__claude__|review|0|<out>|same:claude:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a per-target identity with a leading tab likewise|current:claude models:claude+codex model:claude=TABclaude|review|0|<out>|same:claude:claude single:codex:review:claude written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a padded session identity resolves instead of refusing as unspelled|current:_codex_|review|0|<out>|same:codex:codex single:claude:review:codex written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
an explicitly empty roster refuses instead of defaulting|models:|review|1|-|roster-empty refused:none:1|$NONE
an env-prefixed command whose program is missing is skipped as unavailable, not run on env|cmd-env:codex=missing|review|0|<out>|nocli:codex:CODEX single:claude:review:none written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
an env prefix with no program word after its assignments is unavailable|cmd-env:codex=none|review|0|<out>|nocli:codex:CODEX single:claude:review:none written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
control: an env-prefixed command whose program resolves is taken and run|cmd-env:codex=codex|review|0|<out>|single:codex:review:none written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
an env option ahead of the assignments is parsed, not taken for the program: a resolving program is taken and run|cmd-envopt:codex=codex|review|0|<out>|single:codex:review:none written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
an env option ahead of a missing program is still unavailable|cmd-envopt:codex=missing|review|0|<out>|nocli:codex:CODEX single:claude:review:none written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
a leading exec is a shell builtin the launcher cannot exec, so the entry is unavailable even with its program resolving|cmd-exec:codex=codex|review|0|<out>|nocli:codex:CODEX single:claude:review:none written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
a PATH the env prefix sets is where the program is looked up: found only there, it is taken and run|cmd-lookup:codex=path-private|review|0|<out>|single:codex:review:none written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a PATH the env prefix sets without the program makes it unavailable though the caller's PATH has it|cmd-lookup:codex=path-away|review|0|<out>|nocli:codex:CODEX single:claude:review:none written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
env -i leaves the system default PATH, which lacks the program|cmd-lookup:codex=clear|review|0|<out>|nocli:codex:CODEX single:claude:review:none written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
env -u PATH likewise|cmd-lookup:codex=unset-path|review|0|<out>|nocli:codex:CODEX single:claude:review:none written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
env -C resolves a relative program from its directory: detect takes it, not running it, as BSD env has no -C|cmd-lookup:codex=chdir-private|detect|0|codex|-|$NONE
env -C into a directory without the relative program makes it unavailable|cmd-lookup:codex=chdir-away|detect|0|claude|nocli:codex:CODEX|$NONE
the last env -C names the directory, from --cwd, not chained onto an earlier one|cmd-lookup:codex=chdir-last|detect|0|claude|nocli:codex:CODEX|$NONE
an env option the check does not read, BSD -P, judges the command on env itself rather than on the option|cmd-lookup:codex=bsd-path|detect|0|codex|-|$NONE
a GNU signal option likewise|cmd-lookup:codex=signal|detect|0|codex|-|$NONE
an all-unavailable roster names availability, not identity, as its cause|cmd:claude=missing cmd:codex=missing|review|1|-|nocli:codex:CODEX nocli:claude:CLAUDE refused:none:2 availability|$NONE
copilot with no declared model has no identity and is skipped, whatever its command: a different harness is not a different model|models:copilot+codex cmd:copilot=extra|review|0|<out>|target-undeclared:copilot:COPILOT single:codex:review:none written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
control: copilot declared on an OpenAI model is taken from a Claude session|current:claude models:copilot+claude cmd:copilot=extra model:copilot=gpt-5.5|review|0|<out>|single:copilot:review:claude written|calls=claude:0,codex:0,extra:1 art=external-copilot/$OWN files=out
copilot declared on the session's own model is excluded as that model|current:codex models:copilot+claude cmd:copilot=extra model:copilot=gpt-5.5|review|0|<out>|same:copilot:codex single:claude:review:codex written|calls=claude:1,codex:0,extra:0 art=external-claude/$OWN files=out
a Copilot spelling of the name is the same harness and is skipped the same way|models:Copilot+codex cmd:copilot=extra|review|0|<out>|target-undeclared:Copilot:COPILOT single:codex:review:none written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a pi target with a command and no declared model is skipped: pi fronts a selectable model too|models:pi+codex cmd:pi=extra|review|0|<out>|target-undeclared:pi:PI single:codex:review:none written|calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out
a declared copilot with no command refuses naming the command, with no availability verdict|models:copilot model:copilot=gpt-5.5|review|1|-|nocmd:copilot:COPILOT refused:none:1|$NONE
mixed causes: both skip reasons stand with no availability verdict on top|current:claude models:claude+codex cmd:codex=missing|review|1|-|same:claude:claude nocli:codex:CODEX refused:claude:2|$NONE
"

run_table "target selection" "$DEFAULTS" "$ROWS"

# A consumer roster naming both stock Copilot entries, with nothing else
# configured but the claude and codex lanes: the stock entries resolve their
# command, model, room check and inline diff from the package, pi stubbed,
# agent-runtime's account pick answering room. A Claude session skips both Claude-backed
# entries and takes GPT on Copilot. An unset roster names them after claude
# and codex, so each is reached only when the entry of its model ahead of it
# is not taken.
STOCK_DEFAULTS="ps:none current:claude models:pi-copilot+claude+pi-copilot-gpt+codex count:1 cmd:claude=claude cmd:codex=codex pi:stub runtime:room tier:class"
# What the stock commands run: each entry's pi argv and agent-runtime room check, and
# the suffix of a row in which no stock entry ran.
pi_argv() { printf -- '-p --no-session --no-extensions --model github-copilot/%s --thinking high --tools read,grep,find,ls' "$1"; }
pick_argv() { printf 'accounts pick --env --max-pct 100 --harness pi --native-model github-copilot/%s' "$1"; }
OPUS_PI="$(pi_argv claude-opus-5.5)" GPT_PI="$(pi_argv gpt-6.2-sol)"
OPUS_PICK="$(pick_argv claude-opus-5.5)" GPT_PICK="$(pick_argv gpt-6.2-sol)"
NO_STOCK="pi=- runtime=- seat=none inline=-"
SAME_TWO="same:pi-copilot:claude same:claude:claude"
GPT_ROOM="stockroom:pi-copilot-gpt:PI_COPILOT_GPT:runtime-seat"
GPT_TAKEN="calls=claude:0,codex:0,extra:1 art=external-pi-copilot-gpt/$OWN files=out"
CODEX_TAKEN="calls=claude:0,codex:1,extra:0 art=external-codex/$OWN files=out"

# label|world|command|rc|out|err|calls art files pi runtime seat inline
STOCK_ROWS="
an unset roster takes the package roster, claude and codex ahead of the Copilot entries, so a Claude session reviews on codex and no stock entry runs|models:-|review|0|<out>|same:claude:claude single:codex:review:claude written|$CODEX_TAKEN $NO_STOCK
on the package roster a Claude session whose codex is not installed falls back to GPT on Copilot, never to Claude on Copilot|models:- cmd:codex=missing|review|0|<out>|same:claude:claude nocli:codex:CODEX same:pi-copilot:claude $GPT_ROOM single:pi-copilot-gpt:review:claude written|$GPT_TAKEN pi=$GPT_PI runtime=$GPT_PICK seat=runtime-seat inline=true
on the package roster a Copilot session declared on a GPT model whose claude is not installed falls back to Claude on Copilot, never to GPT|models:- ps:copilot current:openai/gpt-6.2-sol cmd:claude=missing|review|0|<out>|nocli:claude:CLAUDE same:codex:codex stockroom:pi-copilot:PI_COPILOT:runtime-seat single:pi-copilot:review:codex written|calls=claude:0,codex:0,extra:1 art=external-pi-copilot/$OWN files=out pi=$OPUS_PI runtime=$OPUS_PICK seat=runtime-seat inline=true
an explicit roster naming the stock entries gets them with no other key: a Claude session skips both Claude-backed entries to review on GPT on Copilot, read-only, the diff inline, on the seat its room check picked|-|review|0|<out>|$SAME_TWO $GPT_ROOM single:pi-copilot-gpt:review:claude written|$GPT_TAKEN pi=$GPT_PI runtime=$GPT_PICK seat=runtime-seat inline=true
a Codex session takes Claude on Copilot first|current:codex|review|0|<out>|stockroom:pi-copilot:PI_COPILOT:runtime-seat single:pi-copilot:review:codex written|calls=claude:0,codex:0,extra:1 art=external-pi-copilot/$OWN files=out pi=$OPUS_PI runtime=$OPUS_PICK seat=runtime-seat inline=true
with pi not installed the entry is unavailable before its room check is spent, and codex reviews|pi:missing|review|0|<out>|$SAME_TWO nocli:pi-copilot-gpt:PI_COPILOT_GPT single:codex:review:claude written|$CODEX_TAKEN $NO_STOCK
with agent-runtime not installed the room check is unavailable, never room, and codex reviews|runtime:none|review|0|<out>|$SAME_TWO stockroomunavail:pi-copilot-gpt:PI_COPILOT_GPT single:codex:review:claude written|$CODEX_TAKEN $NO_STOCK
a walled Copilot seat is refused and codex reviews|runtime:walled|review|0|<out>|$SAME_TWO roomsaid:runtime:walled stockroomrefused:pi-copilot-gpt:PI_COPILOT_GPT:3 single:codex:review:claude written|$CODEX_TAKEN pi=- runtime=$GPT_PICK seat=none inline=-
a global install, in no repository, never runs an agent-runtime under the working directory, the tree under review: the stock check is unavailable and codex reviews|install:global|review|0|<out>|$SAME_TWO stockroomnoroot:pi-copilot-gpt:PI_COPILOT_GPT single:codex:review:claude written|$CODEX_TAKEN $NO_STOCK
a room check set empty is no check, as for every entry|marker:SECOND_OPINION_PI_COPILOT_GPT_ROOM_CMD=|review|0|<out>|$SAME_TWO single:pi-copilot-gpt:review:claude written|$GPT_TAKEN pi=$GPT_PI runtime=- seat=- inline=true
an inline diff set to anything but 1 is off|inline:pi-copilot-gpt=0|review|0|<out>|$SAME_TWO $GPT_ROOM single:pi-copilot-gpt:review:claude written|$GPT_TAKEN pi=$GPT_PI runtime=$GPT_PICK seat=runtime-seat inline=false
a consumer command replaces the entry's stock model, room check and inline diff with its own settings|cmd:pi-copilot-gpt=extra|review|0|<out>|$SAME_TWO single:pi-copilot-gpt:review:claude written|$GPT_TAKEN pi=- runtime=- seat=- inline=false
two opinions from a session with no model are the two Copilot entries, claude being Claude on Copilot's model again|current:none count:2|review|0|<out>|stockroom:pi-copilot:PI_COPILOT:runtime-seat multi:pi-copilot+pi-copilot-gpt:none selected:claude:claude $GPT_ROOM union:2|calls=claude:0,codex:0,extra:2 art=external-union(pi-copilot+pi-copilot-gpt)/pass/b=-/s=-/cov=full/req=2/sel=2/lanes=pi-copilot:ok,pi-copilot-gpt:ok/dedupe=0/0/0/0/head=head/union=true files=out,out.pi-copilot-gpt,out.pi-copilot pi=$OPUS_PI;$GPT_PI runtime=$OPUS_PICK;$OPUS_PICK;$GPT_PICK;$GPT_PICK seat=runtime-seat inline=true
"

run_table "stock Copilot entries" "$STOCK_DEFAULTS" "$STOCK_ROWS" stock_state

echo "=== paced stock Copilot entries ==="
while IFS='|' read -r scenario codex_state codex_reply command attempts seats paced; do
  build "paced-$scenario" current:none models:pi-copilot+codex count:1 \
    cmd:codex=codex pi:stub runtime:room "room:codex=$codex_state" "codex:$codex_reply"
  # Model the stock pick's paced response while keeping its env prefix.
  printf 'exit 6\n' >>"$ROW/bin/room-room-runtime"
  got="$(run "$command")"
  assert_eq "${got%% *}" rc=0 "$scenario: review succeeds"
  assert_eq "$(jq -r '.qa_metadata.attempts | map(.name) | join(",")' "$ROW/out/out.json")" "$attempts" \
    "$scenario: review attempt order"
  assert_eq "$(room_state)" "$seats" "$scenario: selected account and room checks"
  # The ordinary case also needs to distinguish deferral from the old
  # refusal, since either would select Codex for this invocation.
  assert_eq "$(grep -c -F -- '→ skipping pi-copilot: room check refused' "$ROW/stderr" || :)" 0 \
    "$scenario: the stock pick is eligible"
  assert_eq "$(grep -c -F -- '→ room: pi-copilot runs paced' "$ROW/stderr" || :)" "$paced" \
    "$scenario: the selected paced lane reports its pacing"
done <<'ROWS'
ordinary|room|clean|review|codex|seat=claude:none,codex:codex-seat,extra:none rooms=codex:1,runtime:1|0
walled|walled|clean|review|pi-copilot|seat=claude:none,codex:none,extra:runtime-seat rooms=codex:1,runtime:1|1
forced|room|clean|review --target pi-copilot|pi-copilot|seat=claude:none,codex:none,extra:runtime-seat rooms=runtime:1|1
invocation-failed|room|down|review|codex,pi-copilot|seat=claude:none,codex:codex-seat,extra:runtime-seat rooms=codex:1,runtime:1|1
ROWS

# Must-fail control: a Copilot-first package roster, in a disposable copy,
# turns the unset-roster row red: the Claude session reaches GPT on Copilot.
# shellcheck disable=SC2086 # STOCK_DEFAULTS is a word list
build stock-control $STOCK_DEFAULTS models:-
mutate_script "$SO" 'DEFAULT_MODELS="claude codex pi-copilot pi-copilot-gpt"' 'DEFAULT_MODELS="pi-copilot claude pi-copilot-gpt codex"'
assert_eq "$(run review) $(stock_state)" "rc=0 out=<out> err=$(err_text "$SAME_TWO $GPT_ROOM single:pi-copilot-gpt:review:claude written") $GPT_TAKEN pi=$GPT_PI runtime=$GPT_PICK seat=runtime-seat inline=true" \
  'control: under a Copilot-first package roster an unset roster reaches GPT on Copilot'

# copilot has no built-in command: a declared copilot target with no
# SECOND_OPINION_COPILOT_CMD is skipped for its command even where a copilot
# executable is on PATH, and that executable never runs.
echo "=== copilot has no built-in command ==="
# shellcheck disable=SC2086 # DEFAULTS is a word list
build copilot-no-cmd $DEFAULTS current:claude models:copilot+codex+claude model:copilot=gpt-5.5
cat >"$ROW/bin/copilot" <<SH
#!/usr/bin/env bash
printf 'ran\n' >"$ROW/copilot-ran"
exec "$ROW/bin/lane-extra"
SH
chmod +x "$ROW/bin/copilot"
got="$(run review)"
assert_eq "$([[ -e "$ROW/copilot-ran" ]] && printf ran || printf 'never ran')" 'never ran' "a copilot executable on PATH is never run without SECOND_OPINION_COPILOT_CMD"
assert_eq "$(grep -c -F -- "$(err_word nocmd:copilot:COPILOT)" "$ROW/stderr")" 1 "the copilot target is skipped naming its missing command, not a missing CLI"
assert_eq "${got%% *}" rc=0 "the next roster entry answers instead"

# A target's own settings come from the project files once the committed
# roster names it, from the settings file and the private env file alike. A
# forced target with spaces in it builds no name, so the private file's
# BASH_ENV is never assigned and no bash program of the run sources it.
echo "=== a target's own settings come from the project files ==="
for file in settings envlocal; do
  # shellcheck disable=SC2086 # DEFAULTS is a word list
  build "target-$file" $DEFAULTS models:- "proj:target-$file"
  assert_eq "$(run detect)" "rc=0 out=my-model err= $NONE" "a target the committed roster names takes its command from the $file file"
done
bash_env_ran() { [[ -e "$ROW/bash-env-ran" ]] && printf ran || printf 'never ran'; }
# shellcheck disable=SC2086 # DEFAULTS is a word list
build target-spaced $DEFAULTS proj:target-spaced
got="$(run detect)"
assert_eq "${got%% err=*} $(bash_env_ran)" "rc=1 out=none never ran" "a forced target with spaces in it asks for no name outside a target's own"
# shellcheck disable=SC2086 # DEFAULTS is a word list
build target-spaced-control $DEFAULTS proj:target-spaced
mutate_script "$SO" '  target_name_valid "$_target" || continue' '  : cut'
got="$(run detect)"
assert_eq "$(bash_env_ran)" ran "control: with the name check cut, the forced target asks for BASH_ENV and a bash program of the run sources it"

echo "=== native reviewer requires a lane account pick ==="
while IFS='|' read -r scenario native target current world location cause; do
  # shellcheck disable=SC2086 # world is a word list
  build "unpicked-$scenario" ps:none "current:$current" "models:$target+$current+my-model" count:1 "bin:$native" \
    orch:installed runtime:room tier:class cmd:my-model=extra model:my-model=deepseek $world
  mkdir -p "$ROW/.$native"
  if [[ "$native" == claude ]]; then printf '{}\n' >"$ROW/.claude/.credentials.json"; else printf '{}\n' >"$ROW/.codex/auth.json"; fi
  case "$scenario" in
    alias-claude)
      W_ENV+=("SECOND_OPINION_NATIVE_CMD=env $ROW/bin/claude --model opus" "SECOND_OPINION_NATIVE_MODEL=claude") ;;
    alias-codex)
      W_ENV+=("SECOND_OPINION_NATIVE_CMD=$ROW/bin/codex exec -s read-only" "SECOND_OPINION_NATIVE_MODEL=codex") ;;
    alias-signal|alias-signal-outside)
      W_ENV+=("SECOND_OPINION_NATIVE_CMD=env --default-signal=PIPE $ROW/bin/claude --model opus" "SECOND_OPINION_NATIVE_MODEL=claude")
      # The existing resolver leaves this GNU env option unresolved. Stub
      # the option on every test host so outside-lane execution is portable.
      host_env=$(type -P env)
      cat >"$ROW/bin/env" <<SH
#!$BASH
if [[ "\${1:-}" == --default-signal=PIPE ]]; then shift; exec "\$@"; fi
exec "$host_env" "\$@"
SH
      chmod +x "$ROW/bin/env" ;;
    unresolved)
      # Even a successful pick may not admit a lane on an unresolved model.
      printf '#!/usr/bin/env bash\nprintf "CLAUDE_CONFIG_DIR=%%s\\n" "%s"\n' "$ROW/.claude" >"$PROJ/.agents/skills/agent-runtime/scripts/agent-runtime" ;;
  esac
  marker_root="" caller="$WORK" review_dir="$WORK"
  case "$location" in
    install) marker_root="$PROJ" ;;
    caller|launch)
      marker_root="$ROW/lane"
      mkdir -p "$marker_root/.agents"
      git init -q "$marker_root"
      git -C "$marker_root" config gc.auto 0
      git -C "$marker_root" config maintenance.auto false
      if [[ "$location" == caller ]]; then
        caller="$marker_root"
        ln -s "$PROJ/skills" "$caller/.agents/skills"
        [[ -L "$caller/.agents/skills" ]] || exit 1
        SO="$caller/.agents/skills/second-opinion/scripts/second-opinion"
      else
        W_ENV+=("CLAUDE_PROJECT_DIR=$marker_root")
      fi ;;
    review)
      review_dir="$ROW/review"
      cp -R "$WORK" "$review_dir"
      marker_root="$review_dir" ;;
    main)
      caller="$ROW/main"
      cp -R "$WORK" "$caller"
      git -C "$caller" config gc.auto 0
      git -C "$caller" config maintenance.auto false
      git -C "$caller" worktree add -q -b ken-2 "$ROW/lane"
      mkdir -p "$caller/.git/lane-mail" "$ROW/lane/tmp/lane-mail/ken-2"
      printf '%s\n' "$ROW/lane" >"$caller/.git/lane-mail/ken-2"
      W_ENV+=("LANE_MAIL_ITEM=KEN-2")
      review_dir="$caller" ;;
  esac
  if [[ -n "$marker_root" ]]; then
    mkdir -p "$marker_root/.git/lane-mail"
    printf '%s\n' "$marker_root" >"$marker_root/.git/lane-mail/ken-1"
  fi
  got="$(cd -- "$caller" && WORK="$review_dir" run review)"
  assert_eq "${got%% *}" rc=0 "$scenario: the review completes"
  if [[ "$location" != outside ]]; then
    assert_eq "$(count "$native"):$(count extra)" 0:1 "$scenario: a lane skips the unpicked reviewer and continues"
    assert_eq "$(grep -c -F "$cause" "$ROW/stderr" || :)" 1 "$scenario: the skip names the cause"
  else
    assert_eq "$(count "$native"):$(count extra)" 1:0 "$scenario: home sign-in is reachable without the lane rule"
  fi
  case "$scenario" in
    alias-signal|alias-signal-outside)
      assert_eq "$(test -e "$ROW/runtime-argv" && printf picked || printf absent)" absent "$scenario: no account is judged for the unresolved wrapper" ;;
  esac
done <<'ROWS'
lane|claude|Claude|codex|-|install|AGENT_RUNTIME_ACCOUNT_DIRS
outside|claude|Claude|codex|-|outside|-
custom|claude|Claude|codex|accounts:listed cmd:claude=claude|install|a lane requires the built-in command
unresolved|claude|Claude|codex|accounts:listed tier:none|install|lane account pick requires a resolved model
alias-claude|claude|native|codex|accounts:listed|install|a lane requires the built-in command
alias-codex|codex|native|claude|accounts:listed|install|a lane requires the built-in command
alias-signal|claude|native|codex|accounts:listed|install|unresolved env wrapper
alias-signal-outside|claude|native|codex|accounts:listed|outside|-
linked-caller|claude|Claude|codex|-|caller|AGENT_RUNTIME_ACCOUNT_DIRS
global-cwd|claude|Claude|codex|install:global|review|AGENT_RUNTIME_ACCOUNT_DIRS
claude-launch|codex|Codex|claude|-|launch|AGENT_RUNTIME_ACCOUNT_DIRS
main-checkout|claude|Claude|codex|-|main|AGENT_RUNTIME_ACCOUNT_DIRS
ROWS
# A protected local worker carries both variables, a cloud worker the first
# alone. The world would select codex, and in the protected rows it also has
# an undeclared model, so the one reason shown is the worker's own.
echo "=== protected worker ==="
while IFS='|' read -r scenario grants current command rc out calls; do
  # shellcheck disable=SC2086
  build "protected-$scenario" $DEFAULTS "current:$current" ps:copilot
  W_ENV+=("AGENT_RUNTIME_CONFINED=1")
  [[ "$grants" == - ]] || W_ENV+=("AGENT_RUNTIME_GRANTS=$grants")
  got="$(run "$command")"
  assert_eq "${got%% err=*}" "rc=$rc out=$out" "$scenario: exit and answer"
  assert_eq "claude:$(count claude),codex:$(count codex)" "$calls" "$scenario: reviewers run"
  if [[ "$rc" == 1 ]]; then
    assert_eq "$(grep -c '^wait: ' "$ROW/stdout" || :)" 0 "$scenario: nothing to wait for"
    assert_eq "$(grep -c '^→ skipping ' "$ROW/stderr" || :)" 1 "$scenario: one line"
    # review-pr.md copies the reason to the overseer from the refusal's JSON.
    assert_eq "$(sed -n '/^{$/,/^}$/p' "$ROW/stderr" | jq -r '.candidates | join(";")')" \
      "session: the review is not available in a protected worker; the overseer can run it" \
      "$scenario: the reason"
  fi
done <<'ROWS'
detect|/fixture/grants.json|-|detect|1|none|claude:0,codex:0
review|/fixture/grants.json|-|review --foreground|1|-|claude:0,codex:0
quick|/fixture/grants.json|-|quick --foreground|1|-|claude:0,codex:0
cloud-detect|-|claude|detect|0|codex|claude:0,codex:0
cloud-review|-|claude|review|0|<out>|claude:0,codex:1
ROWS
finish
