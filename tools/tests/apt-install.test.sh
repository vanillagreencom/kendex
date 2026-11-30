#!/usr/bin/env bash
# Surface: tools/apt-install. Inputs: that script.
# A fake sudo, dpkg and apt-get stand in for the runner's: dpkg prints the
# row's architecture, and apt-get records each call as
# `<mirror> <verb> <packages>` and keeps a copy of the sources file the call
# read. The mirror is `image` when the call read the image's sources file and
# `official` otherwise.
#
# The rows table is `label|arch|image_first|fail|rc|calls|out`:
#   arch    what dpkg prints, `-` for a dpkg that fails
#   image_first  `1` exercises the libdbus cache-miss path
#   fail    `<mirror>:<verb>:<status>` failures, `stall` to wait for the
#           deadline, `warn` for a transient update warning, `-` for none
#   rc      the tool's exit status
#   calls   the apt-get calls in order, `;`-terminated
#   out     the tool's output lines, `;`-terminated, `-` for none. The
#           `::warning` line is a workflow command the Actions runner turns
#           into the run summary's annotation, and the `apt-install:` line is
#           the keyed refusal the header defines.
set -euo pipefail

TEST_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
TOOL="$(cd -- "$TEST_DIR/.." && pwd -P)/apt-install"
REAL_TIMEOUT="$(command -v timeout)"
TMP_ROOT="$(mktemp -d)" || { echo 'apt-install.test: scratch=mktemp-failed' >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo "apt-install.test: scratch=not-a-directory value=[$TMP_ROOT]" >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo 'apt-install.test: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

PASS=0
assert_eq() {
  [[ $1 == "$2" ]] || { printf 'FAIL: %s: expected [%s], got [%s]\n' "$3" "$2" "$1" >&2; exit 1; }
  PASS=$((PASS + 1))
  printf 'ok: %s\n' "$3"
}

mkdir -p "$TMP_ROOT/bin"
cat >"$TMP_ROOT/bin/sudo" <<'SUDO'
#!/usr/bin/env bash
exec "$@"
SUDO
cat >"$TMP_ROOT/bin/apt-get" <<'APT'
#!/usr/bin/env bash
set -euo pipefail
sourcelist='' sourceparts='' timeout='' archives='' update_error='' mode='' verb='' packages=()
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o)
      case "$2" in
        Dir::Etc::sourcelist=*) sourcelist="${2#*=}" ;;
        Dir::Etc::sourceparts=*) sourceparts="${2#*=}" ;;
        Dir::Cache::archives=*) archives="${2#*=}" ;;
        Acquire::https::Timeout=*) timeout="${2#*=}" ;;
        APT::Update::Error-Mode=*) update_error="${2#*=}" ;;
      esac
      shift 2 ;;
    --download-only) mode=download; shift ;;
    --no-download) mode=local; shift ;;
    --error-on=any) update_error=any; shift ;;
    -y) shift ;;
    clean)
      [ -n "$APT_ARCHIVES_DIR" ] && [ "$archives" = "$APT_ARCHIVES_DIR" ] || exit 92
      rm -f -- "$archives"/*.deb
      printf 'clean;' >>"$FAKE_LOG_DIR/calls"
      exit 0 ;;
    update | install) verb="$1"; shift ;;
    *) packages+=("$1"); shift ;;
  esac
done
[ "$sourceparts" = /dev/null ] || { echo "sourceparts=$sourceparts" >&2; exit 90; }
[ "$timeout" = 30 ] || { echo "acquire-timeout=$timeout" >&2; exit 91; }
[ "$archives" = "$APT_ARCHIVES_DIR" ] || exit 92
mirror=official
[ "$sourcelist" != "$APT_IMAGE_SOURCES" ] || mirror=image
cp -- "$sourcelist" "$FAKE_LOG_DIR/$mirror.sources"
if [ "$verb" = install ] && [ -n "$mode" ]; then verb="$mode"; fi
call="$mirror $verb"
[ "${#packages[@]}" -eq 0 ] || call+=" ${packages[*]}"
printf '%s;' "$call" >>"$FAKE_LOG_DIR/calls"
# The timeout shim gives each invocation its own token. Requiring the same
# token for both calls detects an untimed download or a second deadline.
if [ "$verb" = update ]; then
  printf '%s\n' "${FAKE_DEADLINE_ID:-}" >"$FAKE_LOG_DIR/$mirror.deadline"
elif [ "$verb" = download ]; then
  update_deadline="$(cat "$FAKE_LOG_DIR/$mirror.deadline")"
  [ -n "$update_deadline" ] && [ "$update_deadline" = "${FAKE_DEADLINE_ID:-}" ] || exit 94
fi
for failure in $FAKE_FAIL; do
  [ "${failure%:*}" = "$mirror:$verb" ] || continue
  if [ -n "$archives" ]; then touch "$archives/failed.deb"; fi
  case "${failure##*:}" in
    stall) exec sleep 30 ;;
    warn)
      [ "$update_error" != any ] || exit 100
      break ;;
    *) exit "${failure##*:}" ;;
  esac
done
if [ "$verb" = download ] && [ -n "$archives" ]; then touch "$archives/success.deb"; fi
# A local install that takes longer than the download limit must still finish.
if [ "$verb" = local ] && [[ $FAKE_FAIL == *:stall ]]; then sleep 1.1; fi
APT
cat >"$TMP_ROOT/bin/dpkg" <<'DPKG'
#!/usr/bin/env bash
[ "$*" = --print-architecture ] && [ -n "$FAKE_ARCH" ] || exit 2
printf '%s\n' "$FAKE_ARCH"
DPKG
cat >"$TMP_ROOT/bin/timeout" <<'TIMEOUT'
#!/usr/bin/env bash
[ -z "$APT_ARCHIVES_DIR" ] || [ "$2" = 45s ] || exit 93
export FAKE_DEADLINE_ID="$$"
# Shorten the timer in the stall fixture. GNU timeout still sends the signal.
if [[ $FAKE_FAIL == *:stall ]]; then
  exec "$REAL_TIMEOUT" "$1" 1s "${@:3}"
fi
exec "$REAL_TIMEOUT" "$@"
TIMEOUT
chmod +x "$TMP_ROOT/bin/sudo" "$TMP_ROOT/bin/apt-get" "$TMP_ROOT/bin/dpkg" "$TMP_ROOT/bin/timeout"

# The two URI forms the image's sources carry for the Ubuntu archive.
cat >"$TMP_ROOT/ubuntu.sources" <<'SOURCES'
Types: deb
URIs: mirror+file:/etc/apt/apt-mirrors.txt
Suites: noble noble-updates noble-backports
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

Types: deb
URIs: http://azure.archive.ubuntu.com/ubuntu/
Suites: noble-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
SOURCES
IMAGE_BYTES="$(cat "$TMP_ROOT/ubuntu.sources")"
OFFICIAL_BYTES='Types: deb
URIs: https://archive.ubuntu.com/ubuntu/
Suites: noble noble-updates noble-backports
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

Types: deb
URIs: http://archive.ubuntu.com/ubuntu/
Suites: noble-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg'

run_tool() { # ARCH FAIL PACKAGE...
  local arch="$1" fail="$2" line archives=''
  local command=("$BASH" "$TOOL")
  shift 2
  rm -rf -- "$TMP_ROOT/log" "$TMP_ROOT/runner-temp" "$TMP_ROOT/archives"
  mkdir -p "$TMP_ROOT/log" "$TMP_ROOT/runner-temp"
  if [ "${image_first:-}" = 1 ]; then
    archives="$TMP_ROOT/archives"
    mkdir "$archives"
  fi
  : >"$TMP_ROOT/log/calls"
  if [[ $fail == *:stall ]]; then
    command=("$REAL_TIMEOUT" --kill-after=1s 6s "${command[@]}")
  fi
  RC=0
  env -i PATH="$TMP_ROOT/bin:$PATH" RUNNER_TEMP="$TMP_ROOT/runner-temp" \
    APT_ACQUIRE_OPTIONS='-o Acquire::Retries=3 -o Acquire::https::Timeout=30' \
    APT_IMAGE_SOURCES="$TMP_ROOT/ubuntu.sources" \
    APT_IMAGE_FIRST="${image_first:-}" APT_ARCHIVES_DIR="$archives" REAL_TIMEOUT="$REAL_TIMEOUT" \
    FAKE_LOG_DIR="$TMP_ROOT/log" FAKE_FAIL="$fail" FAKE_ARCH="$arch" \
    "${command[@]}" "$@" >"$TMP_ROOT/out" 2>&1 || RC=$?
  CALLS="$(cat "$TMP_ROOT/log/calls")"
  OUT=''
  while IFS= read -r line; do
    case "$line" in
      '::warning '* | 'apt-install: '*) OUT+="$line;" ;;
    esac
  done <"$TMP_ROOT/out"
}

ROWS="
official installs after an update warning|amd64||official:update:warn|0|official update;official download libdbus-1-dev libgtk-3-dev;official local libdbus-1-dev libgtk-3-dev;|-
official update fails|amd64||official:update:100|0|official update;image update;image download libdbus-1-dev libgtk-3-dev;image local libdbus-1-dev libgtk-3-dev;|::warning title=apt mirror::official=acquire:100, retrying with image sources;
official update stalls|amd64||official:update:stall|0|official update;image update;image download libdbus-1-dev libgtk-3-dev;image local libdbus-1-dev libgtk-3-dev;|::warning title=apt mirror::official=acquire:124, retrying with image sources;
image package download fails|amd64|1|image:download:100|0|image update;image download libdbus-1-dev libgtk-3-dev;clean;official update;official download libdbus-1-dev libgtk-3-dev;official local libdbus-1-dev libgtk-3-dev;|::warning title=apt mirror::image=acquire:100, retrying with official sources;
both updates fail|amd64||official:update:100 image:update:1|1|official update;image update;|::warning title=apt mirror::official=acquire:100, retrying with image sources;apt-install: install=failed official=acquire:100 image=acquire:1;
both installs fail|amd64||official:local:100 image:local:100|1|official update;official download libdbus-1-dev libgtk-3-dev;official local libdbus-1-dev libgtk-3-dev;image update;image download libdbus-1-dev libgtk-3-dev;image local libdbus-1-dev libgtk-3-dev;|::warning title=apt mirror::official=install:100, retrying with image sources;apt-install: install=failed official=install:100 image=install:100;
arm64 installs from the image only|arm64||-|0|image update;image download libdbus-1-dev libgtk-3-dev;image local libdbus-1-dev libgtk-3-dev;|-
arm64 image install fails|arm64||image:local:100|1|image update;image download libdbus-1-dev libgtk-3-dev;image local libdbus-1-dev libgtk-3-dev;|apt-install: install=failed image=install:100;
architecture unreadable|-||-|1||apt-install: arch=unreadable;
"
while IFS='|' read -r label arch image_first fail rc calls out; do
  [ -n "$label" ] || continue
  [ "$arch" != - ] || arch=''
  [ "$fail" != - ] || fail=''
  [ "$out" != - ] || out=''
  run_tool "$arch" "$fail" libdbus-1-dev libgtk-3-dev
  assert_eq "$RC" "$rc" "$label: exit"
  assert_eq "$CALLS" "$calls" "$label: apt-get calls"
  assert_eq "$OUT" "$out" "$label: output"
  [ "$arch" != amd64 ] ||
    assert_eq "$(cat "$TMP_ROOT/log/official.sources")" "$OFFICIAL_BYTES" "$label: the archive.ubuntu.com try keeps the image's suites and key"
  assert_eq "$(cat "$TMP_ROOT/ubuntu.sources")" "$IMAGE_BYTES" "$label: the image's sources are unchanged"
  assert_eq "$(ls -A "$TMP_ROOT/runner-temp")" '' "$label: the rewritten copy is removed"
  [ "$image_first" != 1 ] ||
    assert_eq "$(ls -A "$TMP_ROOT/archives")" 'success.deb' "$label: only the successful try's archives are cached"
done <<<"$ROWS"

run_tool amd64 official:update:100 libdbus-1-dev
assert_eq "$(cat "$TMP_ROOT/log/image.sources")" "$IMAGE_BYTES" "fallback reads the image's own sources"

run_tool amd64 ''
assert_eq "$RC" 2 "no package: usage"
assert_eq "$CALLS" '' "no package: no apt-get call"

printf 'pass: %s   fail: 0\n' "$PASS"
