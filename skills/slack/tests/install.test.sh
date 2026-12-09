#!/usr/bin/env bash
# `slack install`: the unit printed with --print and written under the
# systemd user directory otherwise, its ExecStart naming every root, the
# daemon-reload, enable and restart that follow and the state read after
# them, a reinstall over a running unit restarting it on the new roots, the
# refusals for a missing or failing systemctl, a unit that did not stay
# active, an unbound root and no root, `setup` restarting the unit that
# stands, and `setup` refused with no SLACK_APP_TOKEN while the unit stands.
# The installer's AGENT_RUNTIME_CACHE and XDG_CACHE_HOME, each one set, ride
# into the unit's [Service] section as Environment= lines, and a value the
# unquoted line cannot hold is refused by name with no unit written.
# Controls, one per rule: a mutant whose ExecStart names no root, one whose
# unit drops the Environment= lines, one whose setup no longer restarts the
# unit, and one whose setup no longer needs SLACK_APP_TOKEN before a restart.
set -uo pipefail
. "$(dirname "$0")/lib/harness.sh"

sk_fake_start
echo "=== slack install ==="

ROOT="$(sk_new_root alpha)"
BETA="$(sk_new_root beta)"
sk_bind "$ROOT"
sk_bind "$BETA"
CFG="$SK_TMP/cfg"
UNIT="$CFG/systemd/user/slack-listen.service"
LOG="$SK_TMP/systemctl.log"
BIN="$(sk_fake_systemctl)"

# --- --print writes the unit to stdout and nothing to disk ------------------------
sk_run XDG_CONFIG_HOME="$CFG" -- install --root "$ROOT" --root "$BETA" --print
assert_eq "$RC" 0 "--print exits 0"
assert_has "$OUT" "ExecStart=$SK_SLACK listen --root $ROOT --root $BETA" "the unit's ExecStart runs listen over every root, in order"
assert_has "$OUT" "WorkingDirectory=$ROOT" "the unit's working directory is the first root"
policy() { printf '%s\n' "$1" | awk '/^(OOMPolicy|MemoryMax)=/ {print}'; }
POLICY=$'MemoryMax=256M\nOOMPolicy=continue'
assert_eq "$(policy "$OUT")" "$POLICY" 'the printed unit keeps MemoryMax and surviving processes after an OOM kill'
sk_copy oom-policy
python3 - "${SK_BIN%/scripts/slack}/systemd/slack-listen.service" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
s = p.read_text()
assert s.count('OOMPolicy=continue') == 1
p.write_text(s.replace('OOMPolicy=continue','OOMPolicy=stop'))
PY
sk_run XDG_CONFIG_HOME="$CFG" -- install --root "$ROOT" --print
sk_assert_red "$(policy "$OUT")" "$POLICY" 'control: stopping survivors fails the same printed unit policy assertion'
sk_bin_reset
assert_lacks "$OUT" "@" "every placeholder of the template is filled"
assert_eq "$([ -e "$UNIT" ] && echo present || echo absent)" "absent" "--print writes no unit file"

# --- the installer's runtime cache roots ride into the unit ------------------------------
# service_env OUT — the unit's Environment= lines inside its [Service] section
service_env() { printf '%s\n' "$1" | awk '/^\[/ {s = ($0 == "[Service]")} s && /^Environment=/ {print}'; }
CACHE=/srv/fleet/cache/agent-runtime
XDG=/srv/fleet/xdg-cache
# An empty value is unset, as agent-runtime reads it; the harness exports its own AGENT_RUNTIME_CACHE.
while IFS='|' read -r arc xdg want; do
  sk_run XDG_CONFIG_HOME="$CFG" AGENT_RUNTIME_CACHE="$arc" XDG_CACHE_HOME="$xdg" -- install --root "$ROOT" --print
  assert_eq "$RC|$(service_env "$OUT" | paste -sd' ' -)" "0|$want" "AGENT_RUNTIME_CACHE=${arc:-unset} XDG_CACHE_HOME=${xdg:-unset}: the unit's [Service] carries the set ones"
  [ -n "$arc$xdg" ] || NEITHER="$OUT"
  [ -z "$arc" ] || [ -z "$xdg" ] || BOTH="$OUT"
done <<ROWS
$CACHE|$XDG|Environment=AGENT_RUNTIME_CACHE=$CACHE Environment=XDG_CACHE_HOME=$XDG
$CACHE||Environment=AGENT_RUNTIME_CACHE=$CACHE
|$XDG|Environment=XDG_CACHE_HOME=$XDG
||
ROWS
assert_eq "$NEITHER" "$(printf '%s\n' "$BOTH" | grep -v '^Environment=')" \
  "with neither set, the unit is the one with both set less its Environment= lines"
# A value systemd would not read back unchanged from an unquoted line is refused, naming its variable, with no unit written.
while IFS='|' read -r name value; do
  sk_run XDG_CONFIG_HOME="$SK_TMP/cfg-env" PATH="$BIN:$PATH" AGENT_RUNTIME_CACHE= "$name=$value" -- install --root "$ROOT"
  assert_eq "$RC|${ERR1%%=*}|$(printf '%s' "$ERR1" | cut -d= -f2)|$([ -e "$SK_TMP/cfg-env/systemd/user/slack-listen.service" ] && echo written || echo none)" \
    "2|slack: setting-invalid|$name|none" "$name=[$value] is refused by name and writes no unit"
done <<'ROWS'
AGENT_RUNTIME_CACHE|/srv/fleet/agent runtime
AGENT_RUNTIME_CACHE|/srv/fleet/100%cache
XDG_CACHE_HOME|/srv/fleet/"cache"
XDG_CACHE_HOME|/srv/fleet/back\slash
AGENT_RUNTIME_CACHE|srv/relative
ROWS
sk_mutant environment verbs.py '\.replace\("@ENVIRONMENT@\\n", environment\)' '.replace("@ENVIRONMENT@\\n", "")'
sk_run XDG_CONFIG_HOME="$CFG" AGENT_RUNTIME_CACHE="$CACHE" XDG_CACHE_HOME="$XDG" -- install --root "$ROOT" --print
sk_assert_red "$RC|$(service_env "$OUT" | paste -sd' ' -)" "0|Environment=AGENT_RUNTIME_CACHE=$CACHE Environment=XDG_CACHE_HOME=$XDG" \
  "control: the Environment= lines dropped, the unit carries neither cache root"
sk_bin_reset

# --- install writes the unit, then reloads and enables it -----------------------------
sk_run XDG_CONFIG_HOME="$CFG" PATH="$BIN:$PATH" -- install --root "$ROOT"
assert_eq "$RC=$OUT" "0=slack: installed=$UNIT
slack: enabled=slack-listen.service
slack: active=slack-listen.service" "install prints the unit path, the enabled unit and its active state"
assert_eq "$(sed -n 's/^ExecStart=//p' "$UNIT")" "$SK_SLACK listen --root $ROOT" "the written unit runs listen over the root"
assert_eq "$(policy "$(cat "$UNIT")")" "$POLICY" 'the written unit preserves the printed memory and OOM policy'
assert_eq "$(cat "$LOG")" "--user daemon-reload
--user enable slack-listen.service
--user restart slack-listen.service
--user is-active slack-listen.service" "install reloads the user manager, enables and restarts the unit, then reads its state"
: > "$LOG"
sk_run XDG_CONFIG_HOME="$CFG" PATH="$BIN:$PATH" -- install --root "$ROOT" --root "$BETA"
assert_eq "$RC=$(sed -n 's/^ExecStart=//p' "$UNIT")=$(grep -c '^--user restart slack-listen.service$' "$LOG")" \
  "0=$SK_SLACK listen --root $ROOT --root $BETA=1" "a reinstall adding a root over the active unit restarts it on the new ExecStart"
sk_run XDG_CONFIG_HOME="$CFG" PATH="$BIN:$PATH" FAKE_SYSTEMCTL_ACTIVE=activating -- install --root "$ROOT"
assert_eq "$RC=$ERR1" "2=slack: unit-inactive=slack-listen.service state=activating fix=journalctl --user -u slack-listen.service" \
  "a unit not active after the start wait is refused with the log to read"

# --- setup restarts the unit that stands, and only then ----------------------------------
: > "$LOG"
sk_run XDG_CONFIG_HOME="$CFG" PATH="$BIN:$PATH" SLACK_APP_TOKEN="$SK_APP_TOKEN" -- setup --root "$ROOT"
assert_eq "$RC=$(printf '%s' "$OUT" | sed -n '2p')" "0=slack: restarted=slack-listen.service" "setup prints the unit it restarted"
assert_eq "$(cat "$LOG")" "--user try-restart slack-listen.service" "setup restarts the installed unit"
: > "$LOG"
sk_run XDG_CONFIG_HOME="$SK_TMP/cfg-none" PATH="$BIN:$PATH" -- setup --root "$ROOT"
assert_eq "$RC=$(cat "$LOG")" "0=" "with no unit installed, setup runs no systemctl"
sk_run XDG_CONFIG_HOME="$CFG" PATH="$BIN:$PATH" SLACK_APP_TOKEN="$SK_APP_TOKEN" FAKE_SYSTEMCTL_EXIT=1 -- setup --root "$ROOT"
assert_eq "$RC=$ERR1" "2=slack: systemctl-failed=systemctl --user try-restart slack-listen.service exit=1" \
  "a restart systemctl refuses is refused with its exit status"
assert_eq "$(printf '%s' "$OUT" | sed -n '1p' | cut -d= -f1)=$(printf '%s' "$OUT" | grep -c 'restarted=')" "slack: bound=0" \
  "the binding stands and no restart is claimed"
# The relay the restart starts would exit on the missing token.
: > "$LOG"
sk_run XDG_CONFIG_HOME="$CFG" PATH="$BIN:$PATH" -- setup --root "$ROOT"
assert_eq "$RC=$ERR1=$(cat "$LOG")" "2=slack: setting-missing=SLACK_APP_TOKEN=" \
  "with the unit standing and no SLACK_APP_TOKEN, setup is refused before it restarts the unit"

# --- refusals, one row per rule ------------------------------------------------------------
NOSYS="$(sk_path_without systemctl)"
sk_run XDG_CONFIG_HOME="$SK_TMP/cfg2" PATH="$NOSYS" -- install --root "$ROOT"
assert_eq "$RC=$ERR1" "2=slack: systemctl-missing=run: systemctl --user daemon-reload && systemctl --user enable slack-listen.service && systemctl --user restart slack-listen.service" \
  "without systemctl the refusal names the commands to run"
assert_eq "$([ -f "$SK_TMP/cfg2/systemd/user/slack-listen.service" ] && echo present || echo absent)" "present" \
  "the unit is written before systemctl is looked for"
sk_run XDG_CONFIG_HOME="$SK_TMP/cfg3" PATH="$BIN:$PATH" FAKE_SYSTEMCTL_EXIT=3 -- install --root "$ROOT"
assert_eq "$RC=$ERR1" "2=slack: systemctl-failed=systemctl --user daemon-reload exit=3" "a failing systemctl is refused with its command and exit status"
BARE="$(sk_new_root bare)"
sk_run XDG_CONFIG_HOME="$CFG" -- install --root "$BARE" --print
assert_eq "$RC=$ERR1" "2=slack: root-unbound=$BARE" "an unbound root is refused before anything is written"
sk_run XDG_CONFIG_HOME="$CFG" -- install --print
assert_eq "$RC=${ERR1%%=*}" "2=slack: usage" "install with no --root is a usage refusal"

# --- controls, one mutant per rule --------------------------------------------------------------
sk_mutant roots verbs.py '\*\[f"--root \{r\}" for r in roots\]' '*[]'
sk_run XDG_CONFIG_HOME="$CFG" -- install --root "$ROOT" --print
assert_lacks "$OUT" "--root $ROOT" "control: the roots dropped from ExecStart, the unit names none"
sk_bin_reset

sk_mutant restart verbs.py '"try-restart", UNIT' '"is-active", UNIT'
: > "$LOG"
sk_run XDG_CONFIG_HOME="$CFG" PATH="$BIN:$PATH" SLACK_APP_TOKEN="$SK_APP_TOKEN" -- setup --root "$ROOT"
assert_eq "$(cat "$LOG")" "--user is-active slack-listen.service" "control: the restart replaced, setup restarts nothing"
sk_bin_reset

sk_mutant app-token verbs.py 'settings = load\(need_app_token=unit_stands\(\)\)' 'settings = load(need_app_token=False)'
: > "$LOG"
sk_run XDG_CONFIG_HOME="$CFG" PATH="$BIN:$PATH" -- setup --root "$ROOT"
assert_eq "$RC=$(cat "$LOG")" "0=--user try-restart slack-listen.service" \
  "control: SLACK_APP_TOKEN no longer needed, setup restarts the unit into a relay that exits"
sk_bin_reset

sk_summary
