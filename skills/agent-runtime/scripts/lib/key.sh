# shellcheck shell=bash
# The build key of a shipped runtime crate and the cache it is built into:
# one sha256 over every input the binary is built from, so a binary in the
# user cache is selected only by the bytes it was built from, never by a
# repository revision or a directory name.
#
# agent_runtime_key RUNTIME_DIR prints the 64-hex key of RUNTIME_DIR's
# Cargo.toml, Cargo.lock and every file under src/, each entered into the
# manifest as its path relative to RUNTIME_DIR followed by its own digest, in
# byte order of the paths; then, for every `path = "..."` dependency the
# manifest's [dependencies] tables declare, that crate's inputs the same way,
# under the declared path, recursively. The manifest's digest is the key. A
# changed byte in any input, an added or removed source file, a renamed one,
# or a changed dependency path changes it. orch-runtime declares agent-runtime
# by path, so its key covers both crates.
#
# agent_runtime_cache prints the cache root: $AGENT_RUNTIME_CACHE, else
# $XDG_CACHE_HOME/kendex/agent-runtime, else ~/.cache/kendex/agent-runtime.
# A binary sits at <cache>/bin/<name>-<key>. A successful local build keeps
# release/<name>.d under <cache>/build/<name>/<key> for setup's removal
# pass. Current setup builds in .cargo under that folder and removes .cargo
# after placement. An unfinished build keeps .cargo for retry. The key's
# .lock, .log, .failed and .told-* records sit beside that folder.
#
# Sourced by scripts/setup, scripts/agent-runtime and the wrappers of crates
# that depend on this one, never executed. Wrappers also share the
# foreground setup launch here. Bash 3.2-safe. The caller defines
# `refuse KEY VALUE...` for the diagnostics: digest-tool-missing,
# inputs-missing, inputs-unreadable, manifest-unreadable, digest-failed.
#
# Fleet's fleet-sync fills its runtime cache from artifacts named
# orch-runtime-<key> and agent-runtime-<key>, uploaded by
# .github/workflows/skill-tests.yml in a push run on main or a merge_group
# run on a gh-readonly-queue/main/ branch. Each artifact holds two members:
# the binary and its <name>-<key>.sha256. Fleet relies on the key
# agent_runtime_key computes, that function staying defined in the wrapper's
# shell, the <cache>/bin/<name>-<key> layout, those artifact names, members
# and workflow path, and the wrappers exiting 69 for a missing binary without
# an EXIT trap of their own. Send changes to any of these dependencies to
# Fleet's overseer by peer mail before they land.

# agent_runtime_digest reads stdin and prints its sha256 hex. sha256sum is
# coreutils; macOS ships shasum instead.
# agent_runtime_digest_files FILE... prints `<hex>  <file>` for each FILE in
# argument order, in one process, so a key costs a few processes per crate
# rather than several per input.
if command -v sha256sum >/dev/null 2>&1; then
  agent_runtime_hash_command=(sha256sum)
elif command -v shasum >/dev/null 2>&1; then
  agent_runtime_hash_command=(shasum -a 256)
else
  agent_runtime_hash_command=()
fi

agent_runtime_digest() {
  local row
  [ -n "${agent_runtime_hash_command[0]:-}" ] || return 127
  row="$("${agent_runtime_hash_command[@]}")" || return "$?"
  printf '%s\n' "${row%% *}"
}

agent_runtime_digest_files() {
  [ -n "${agent_runtime_hash_command[0]:-}" ] || return 127
  "${agent_runtime_hash_command[@]}" "$@"
}

agent_runtime_cache() {
  printf '%s\n' "${AGENT_RUNTIME_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/kendex/agent-runtime}"
}

# Kendex confinement protects this cache from workers, and unconfined same-user processes are trusted.
agent_runtime_cached_key() { # ABSOLUTE_RUNTIME_DIR (called in a command substitution)
  local runtime="$1" base="${XDG_CACHE_HOME:-}" leaf memo
  if [ -z "$base" ] && [ -d "${HOME:-}" ]; then base="$HOME/.cache"; fi
  if [ -n "$base" ] && [[ $runtime == /* ]]; then
    [[ $base == /* ]] || base="$PWD/$base"
    leaf="${base%/}/kendex/source-keys"
    if [ ! -L "$leaf" ] &&
      { [ -d "$leaf" ] || (umask 077; mkdir -p -- "$leaf" 2>/dev/null); } &&
      CDPATH= cd -P -- "$leaf" 2>/dev/null &&
      [[ . -ef "$leaf" && ! -L $leaf && -O . && -w . ]]; then
      memo=".$runtime/.key"
      if [ -f "$memo" ] && [ -O "$memo" ] && [ ! -L "$memo" ] &&
        agent_runtime_read_memo "$runtime" "$memo" 2>/dev/null 3<"$memo"; then
        return
      fi
      if agent_runtime_remember_key "$runtime" "$memo" 2>/dev/null; then return; fi
    fi
  fi
  agent_runtime_key "$runtime"
}

agent_runtime_key_stat() {
  # Both formats print integer seconds and all nine nanosecond digits.
  case "$OSTYPE" in
    linux*) LC_ALL=C stat -L -c '%u %f %d:%i %s %.9Z %n' -- "$@" ;;
    darwin*) LC_ALL=C stat -L -f '%u %Xp %d:%i %z %.9Fc %N' -- "$@" ;;
    *) return 1 ;;
  esac
}

agent_runtime_memo_private_dir() { # STAT_LINE
  local owner mode
  IFS=' ' read -r owner mode _ <<<"$1" || return 1
  [[ $owner == "$EUID" && $mode == 4[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F] ]] && (( (16#$mode & 022) == 0 ))
}

agent_runtime_read_memo() { # RUNTIME_DIR MEMO (open on descriptor 3)
  local record record_size origin key copy names offset expected stats owner mode identity size
  local held_owner held_mode held_identity LC_ALL=C IFS=$'\n' restore_glob=false
  local held_path=/dev/fd/3 held_stat
  local -a lines paths
  record="$(</dev/fd/3)" || return 1
  record_size=$((${#record} + 1))
  [[ $- == *f* ]] || restore_glob=true
  set -f
  # shellcheck disable=SC2206 # split record lines without globbing
  lines=($record)
  origin="${lines[0]:-}" key="${lines[1]:-}" copy="${lines[2]:-}" names="${lines[3]:-}"
  IFS=$'\t'
  # shellcheck disable=SC2206 # split paths at tabs without globbing
  paths=($names)
  if "$restore_glob"; then set +f; fi
  [[ $origin == "$1" && ${#key} == 64 && $key != *[!0-9a-f]* &&
    $copy == "${key:0:32} ${key:32}" && $names == "/"* && ${record: -4} == $'\n'end ]] || return 1
  # Byte offsets isolate the short trust rows from the larger source inventory.
  offset=$((${#origin} + ${#key} + ${#copy} + ${#names} + 4))
  expected="${record:offset:${#record}-offset-3}"
  [[ $OSTYPE != darwin* ]] || held_path=
  stats="$(agent_runtime_key_stat "${paths[@]}" "$2" ${held_path:+"$held_path"} .)" || return 1
  [[ ${stats:0:${#expected}} == "$expected" ]] || return 1
  stats="${stats:${#expected}}"
  IFS=' ' read -r owner mode identity size _ <<<"${stats%%$'\n'*}" || return 1
  stats="${stats#*$'\n'}"
  if [ -z "$held_path" ]; then
    # Darwin's /dev/fd path reports a different device from the open file.
    held_stat="$(agent_runtime_key_stat <&3)" || return 1
    stats="$held_stat"$'\n'"$stats"
  fi
  IFS=' ' read -r held_owner held_mode held_identity _ <<<"${stats%%$'\n'*}" || return 1
  stats="${stats#*$'\n'}"
  [[ $owner == "$EUID" && $held_owner == "$owner" && $held_identity == "$identity" && $size == "$record_size" &&
    $mode == 8[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F] && $held_mode == 8??? ]] && (( (16#$mode & 022) == 0 )) || return 1
  [ ! -L "$2" ] && agent_runtime_memo_private_dir "$stats" || return 1
  printf '%s\n' "$key"
}

agent_runtime_key_snapshot() { # CRATE SCRATCH
  local dir="$1" scratch="$2" found rel snapshot repeated changed
  local -a inputs=("$dir" "$dir/Cargo.toml" "$dir/Cargo.lock")
  [[ $dir != *[$'\t\n']* ]] || return 1
  found="$(cd -- "$dir" && find src -print)" || return 1
  while IFS= read -r rel; do
    [[ $rel == src* && $rel != *$'\t'* ]] || return 1
    inputs+=("$dir/$rel")
  done <<<"$found"
  snapshot="$(agent_runtime_key_stat "${inputs[@]}")" || return 1
  # Catch entries added between the first directory listing and its stat.
  repeated="$(cd -- "$dir" && find src -print)" && [[ $found == "$repeated" ]] || return 1
  # Fall back when stat or the filesystem cannot prove fractional ctime.
  while IFS=' ' read -r _ _ _ _ changed _; do
    [[ $changed =~ ^-?[0-9]+\.[0-9]{9}$ && $changed != *.000000000 ]] || return 1
  done <<<"$snapshot"
  printf '%s\t' "${inputs[@]}" >>"$scratch/paths" && printf '%s\n' "$snapshot" >>"$scratch/stats"
}

agent_runtime_remember_key() ( # RUNTIME_DIR MEMO
  local runtime="$1" memo="$2" directory="${2%/*}" scratch key stats paths_line
  local -a paths
  [[ $runtime != *[$'\t\n']* && ! -L $memo ]] || return 1
  stats="$(agent_runtime_key_stat .)" && agent_runtime_memo_private_dir "$stats" || return 1
  umask 077
  mkdir -p -- "$directory" || return 1
  scratch="$(mktemp -d -- "$directory/.stage.XXXXXXXX")" || return 1
  trap 'rm -f -- "${scratch:?}/paths" "$scratch/stats" "$scratch/key"; rmdir -- "$scratch"' EXIT
  key="$(agent_runtime_key "$runtime" "$scratch")" || return 1
  if paths_line="$(<"$scratch/paths")" && IFS=$'\t' read -r -a paths <<<"$paths_line" &&
    stats="$(agent_runtime_key_stat "${paths[@]}")" && [[ $stats == "$(<"$scratch/stats")" ]]; then
    # Splitting the repeated key catches a damaged key without a digest. The
    # final line makes a truncated record a miss even at a line boundary.
    if [ ! -L "$memo" ] && [ ! -d "$memo" ] &&
      printf '%s\n' "$runtime" "$key" "${key:0:32} ${key:32}" "$paths_line" "$stats" end >"$scratch/key"; then
      mv -f -- "$scratch/key" "$memo" || :
    fi
  fi
  printf '%s\n' "$key"
)

# The staged file has the binary's basename and lives on the same filesystem.
# Link into its parent so a directory at the key path cannot become the
# destination directory. A competing placement keeps its inode.
agent_runtime_place_binary() { # STAGED BINARY
  local staged="$1" binary="$2"
  ln -- "$staged" "${binary%/*}/" 2>/dev/null || [ -e "$binary" ] || [ -L "$binary" ]
}

# The publisher in skill-tests.yml builds on Linux x86_64. Its executable
# can still require libraries the host lacks, so probe it before placement.
agent_runtime_fetch() ( # BINARY
  local binary="$1" name="${1##*/}" tool platform scratch candidates artifact run record expected actual status
  local run_cause="" unread_run=""
  local api="repos/vanillagreencom/kendex/actions"
  # Jarvis matches keyed runtime refusals by prefix. Fetch notices use their own.
  unavailable() {
    printf '%s-fetch: fetch-unavailable cause=%s artifact=%s%s\n' "${name%-*}" "$1" "$name" "${2:+ run=$2}" >&2
    return 1
  }
  for tool in gh jq unzip timeout; do
    command -v "$tool" >/dev/null 2>&1 || { unavailable "tool-missing tool=$tool"; return 1; }
  done
  if ! platform="$(uname -sm)" || [ "$platform" != 'Linux x86_64' ]; then
    unavailable "platform-unsupported platform=$platform"
    return 1
  fi
  mkdir -p -- "${binary%/*}" || { unavailable cache-unwritable; return 1; }
  scratch="$(mktemp -d -- "${binary%/*}/.fetch.XXXXXXXX")" || { unavailable cache-unwritable; return 1; }
  trap 'rm -rf -- "${scratch:?}"' EXIT
  # Foreground and detached setup both try the artifact before Cargo. A
  # stalled request must leave time for setup. The version probe shares
  # the download budget.
  SECONDS=0
  within_budget() {
    local left=$((6 - SECONDS))
    [ "$left" -gt 0 ] || return 124
    timeout -k 1s "${left}s" "$@" </dev/null
  }
  api_read() { GH_PROMPT_DISABLED=1 within_budget gh api --hostname github.com "$@"; }
  candidates="$(api_read --paginate "$api/artifacts?name=$name&per_page=100" |
    jq -rs --arg name "$name" '
      if length == 0 or any(.[]; (.artifacts | type) != "array") then error("artifact listing") else
        [.[] .artifacts[] | select(.name == $name and .expired == false)
          | [.id, .workflow_run.id] | select(all(.[]; type == "number" and . > 0 and floor == .))]
        | unique | reverse[] | @tsv
      end')" || { unavailable listing; return 1; }
  while read -r artifact run; do
    [ -n "$artifact" ] || break
    if ! record="$(api_read "$api/runs/$run")"; then
      run_cause=run-lookup unread_run="$run"
      continue
    fi
    # The installed wrapper has no repo-local tools/ci-job-set. Its
    # PUBLISHED_RUN contract takes provenance from the run record because
    # GitHub's artifact listing omits the event and workflow.
    status=0
    jq -es --argjson run "$run" '
      if length != 1 or (.[0] | type != "object"
        or (all(.id, .repository.id, .head_repository.id; type == "number") | not)
        or (all(.repository.full_name, .path, .event, .head_branch; type == "string") | not))
      then error("workflow run record") else (.[0] | .id == $run
      and .repository.full_name == "vanillagreencom/kendex"
      and .head_repository.id == .repository.id
      and .path == ".github/workflows/skill-tests.yml"
      and ((.event == "push" and .head_branch == "main")
        or (.event == "merge_group" and (.head_branch | startswith("gh-readonly-queue/main/"))))) end' \
      <<<"$record" >/dev/null || status=$?
    case "$status" in
      0) ;;
      1) continue ;;
      *) run_cause=run-parse unread_run="$run"; continue ;;
    esac
    printf '%s-fetch: fetching artifact=%s run=%s\n' "${name%-*}" "$name" "$run" >&2
    if ! { api_read "$api/artifacts/$artifact/zip" >"$scratch/build.zip" &&
      unzip -p "$scratch/build.zip" "$name" >"$scratch/$name" &&
      expected="$(unzip -p "$scratch/build.zip" "$name.sha256")"; }; then
      unavailable download
      return 1
    fi
    actual="$(agent_runtime_digest <"$scratch/$name")" &&
      [ "$expected" = "$actual  $name" ] || { unavailable checksum; return 1; }
    chmod -- 755 "$scratch/$name" || { unavailable placement; return 1; }
    status=0
    within_budget "$scratch/$name" --version >/dev/null || status=$?
    case "$status" in
      0) ;;
      124) unavailable fetch-timeout; return 1 ;;
      137) unavailable probe-interrupted; return 1 ;;
      *) unavailable incompatible; return 1 ;;
    esac
    agent_runtime_place_binary "$scratch/$name" "$binary" || { unavailable placement; return 1; }
    return 0
  done <<<"$candidates"
  unavailable "${run_cause:-no-published-artifact}" "$unread_run"
)

agent_runtime_setup_required() { # BINARY SETUP_PATH KEY
  local name="${1##*/}"
  printf '%s: setup-required key=%s run=%s\n' "${name%-*}" "$3" "$2" >&2
}

# Current setup keeps its claim in the key directory as well as in the
# legacy status link. Older setup can replace the legacy link.
agent_runtime_claim_path() { # BUILD_DIR
  if [ -L "$1/.owner" ] && { [ ! -L "$1.lock" ] || ! agent_runtime_claim_lost "$1/.owner"; }; then
    printf '%s\n' "$1/.owner"
  else
    printf '%s\n' "$1.lock"
  fi
}

# A claim without a PID has ten seconds to hand off from the setup caller.
# Read the same claim in setup, during pruning and while an exact read waits.
agent_runtime_claim_lost() { # LOCK
  local claim
  claim="$(readlink -- "$1" 2>/dev/null)" || claim=""
  # shellcheck disable=SC2086 # the claim's numbers, split on purpose
  set -- $claim
  claim_start="${1:-}" claim_cap="${2:-}" claim_pid="${3:-}"
  case "$#" in
    3) ! kill -0 "$3" 2>/dev/null ;;
    2) [ "$(($(date +%s) - $1))" -ge 10 ] ;;
    *) return 0 ;;
  esac
}

agent_runtime_claim_capped() {
  [ -n "$claim_pid" ] && [ "$(($(date +%s) - claim_start))" -ge "$claim_cap" ]
}

# The runtime declares this alongside its `version` result. Bump the value
# when the read command, record or identity proof becomes incompatible.
agent_runtime_read_generation() { # RUNTIME_DIR
  local generation
  generation="$(awk -F '"' '/^const READ_COMPATIBILITY: &str = "[0-9]+";$/ { print $2 }' \
    "$1/src/main.rs")" || return 1
  case "$generation" in ''|*[!0-9]*) return 1 ;; esac
  printf '%s\n' "$generation"
}

# Generation 1 accepts these pre-marker keys from audited catalog cuts.
# Remove the exception once supported homes have generation-marked binaries.
agent_runtime_legacy_read_key() { # NAME KEY
  case "$1:$2" in
    # f6618e160, 784158366, 6b8ef922f and 1c5463cb7, respectively.
    agent-runtime:6ca747ffd89c3fe87ea085ce734b64f32d88031f59e7e567d20d84b9801e2cf6 | \
    agent-runtime:4ae5d624101db24f9a726a7bf14ccfa5408d7e10953974258f040f9aba114982 | \
    agent-runtime:60cadd255bfe9fca67abc3ea64eb10f99bf9c021007d9f3da30e800471e89c96 | \
    agent-runtime:c52e149fae4a2766faef14503d7a78500c0a608c674a9688fd573ddfaaf1d25a | \
    orch-runtime:51d49383fe308f022607d4f95b0615d6c98c3400de9e440d3851e4d4624c9617 | \
    orch-runtime:596925381daab8ed094d2806e1d19950d0d869828e7c6b2edb5be57c7855e722 | \
    orch-runtime:22b835dd5de08a3b814e788f253ebb7c21b69f37492ae58dbfd916c52ea024e6 | \
    orch-runtime:2133ac2c417c6e70211d713704a5e6aa3980c292c12a77a35905667e49c7861e) return 0 ;;
    *) return 1 ;;
  esac
}

# Version probes start with the newest usable-looking cache entry, and stop
# at the first match. Only the setup's fixed-form keyed names reach ls.
agent_runtime_older_reader() { # BINARY NAME GENERATION
  local binary="$1" name="$2" generation="$3"
  local candidate key sorted
  local -a entries probe
  entries=() probe=()
  if command -v timeout >/dev/null 2>&1; then
    probe=(timeout -k 1s 1s)
  elif command -v gtimeout >/dev/null 2>&1; then
    probe=(gtimeout -k 1s 1s)
  fi
  for candidate in "${binary%/*}/$name-"*; do
    [ "$candidate" != "$binary" ] && [ -f "$candidate" ] && [ -x "$candidate" ] || continue
    key="${candidate##*-}"
    case "$key" in *[!0-9a-f]*) continue ;; esac
    [ "${#key}" -eq 64 ] || continue
    entries+=("${candidate##*/}")
  done
  [ "${#entries[@]}" -gt 0 ] || return 1
  sorted="$(cd -- "${binary%/*}" && ls -1t -- "${entries[@]}")" || return 1
  while IFS= read -r candidate; do
    key="${candidate##*-}"
    candidate="${binary%/*}/$candidate"
    if [ "$generation" = 1 ] && agent_runtime_legacy_read_key "$name" "$key"; then
      printf '%s\n' "$candidate"
      return 0
    elif command -v jq >/dev/null 2>&1 &&
      ${probe[@]+"${probe[@]}"} "$candidate" version </dev/null 2>/dev/null |
      jq -es --arg generation "$generation" --arg name "$name" '
        length == 1 and (.[0] | .ok == true and .protocol == .result.protocol
          and (.protocol | startswith($name + "-v")) and .result.read_compatibility == $generation)
      ' >/dev/null 2>&1; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done <<<"$sorted"
  return 1
}

# A compatible read leaves the exact key's fetch and build to detached setup.
# Its runtime owns the reply and stderr. Setup puts worker output in the log.
agent_runtime_prepare_read() { # BINARY BUILDER RUNTIME_DIR NAME
  local binary="$1" builder="$2" runtime="$3" name="$4" generation fallback
  generation="$(agent_runtime_read_generation "$runtime")" || return 1
  fallback="$(agent_runtime_older_reader "$binary" "$name" "$generation")" || return 1
  "$builder" --runtime "$runtime" --name "$name" --detach --fetch >/dev/null 2>&1 || :
  if [ -x "$binary" ]; then
    printf '%s\n' "$binary"
  else
    printf '%s\n' "$fallback"
  fi
}

# Without a compatible reader, the wrapper waits on the same detached claim.
# A caller's timeout ends the wrapper while the capped worker retains its claim.
agent_runtime_wait_read() { # BINARY BUILDER RUNTIME_DIR NAME [SETUP_PATH]
  local binary="$1" builder="$2" runtime="$3" name="$4"
  local setup="${5:-$builder}"
  local key="${1##*-}" claim_start claim_cap claim_pid setup_log detail cause='artifact-unavailable'
  local build="${1%/bin/*}/build/$name/${1##*-}" claim
  if setup_log="$("$builder" --runtime "$runtime" --name "$name" --detach --fetch --retry-build 2>&1)"; then
    while [ ! -x "$binary" ]; do
      claim="$(agent_runtime_claim_path "$build")"
      [ -L "$claim" ] || break
      if agent_runtime_claim_lost "$claim"; then
        [ ! -L "$claim" ] || cause='build-lost'
        break
      fi
      if agent_runtime_claim_capped; then
        cause='build-capped'
        break
      fi
      sleep 0.2
    done
    [ ! -x "$binary" ] || return 0
    if [ -f "$build.failed" ]; then cause="$(cat -- "$build.failed")" || cause='build-record-unreadable'; fi
    setup_log="$name-setup: runtime-unbuilt cause=$cause key=$key log=$build.log"
  fi
  # Jarvis's session reader uses the first diagnostic. Its shell reader uses
  # the last keyed line. Keep the setup command authoritative for both.
  agent_runtime_setup_required "$binary" "$setup" "$key"
  if [ -n "$setup_log" ]; then
    while IFS= read -r detail; do
      printf 'setup detail: %s\n' "$detail" >&2
    done <<<"$setup_log"
  fi
  return 69
}

agent_runtime_prepare() { # BINARY SETUP_PATH KEY
  local binary="$1" setup="$2" key="$3" fetch_log name="${1##*/}"
  if command -v cargo >/dev/null 2>&1; then
    # The fetch runs inside the job, so a caller whose bound ends while a
    # request stalls has already read this line and leaves setup running.
    printf '%s: setup-building key=%s run=%s\n' "${name%-*}" "$key" "$setup" >&2
    agent_runtime_run_setup "$binary" "$setup"
    return
  fi
  if fetch_log="$(agent_runtime_fetch "$binary" 2>&1)" || [ -x "$binary" ]; then
    [ -z "$fetch_log" ] || printf '%s\n' "$fetch_log" >&2
    return 0
  fi
  # Jarvis's jarvis_bound forwards only the first line of a refusal.
  agent_runtime_setup_required "$binary" "$setup" "$key"
  [ -z "$fetch_log" ] || printf '%s\n' "$fetch_log" >&2
  return 69
}

# Opt-in tracing keeps the wrapper's normal stderr contract. Cumulative
# times are relative to the shell running each wrapper or setup.
agent_runtime_setup_step() { # COMPONENT KEY STEP
  [ "${AGENT_RUNTIME_TRACE_SETUP:-0}" = 1 ] || return 0
  printf '%s: setup-step key=%s step=%s elapsed_seconds=%s\n' "$1" "$2" "$3" "$SECONDS" >&2
}

# The job tries the published build, then setup where none was placed. It
# has its own process group, so it survives a caller's group timeout. Relay
# both streams to the caller's stderr while it reads. If that pipe closes,
# keep draining so setup never writes to a broken pipe.
#
# On macOS the forked job can print `child setpgid ... Operation not
# permitted` before its own redirects apply, and that line tells of no fault.
# So this shell's stderr is /dev/null while the job starts, and its stdout,
# which nothing here writes, holds the caller's stderr. A failed fork ends the
# shell it happens in, so the EXIT trap tells the caller. Bash 5.2 can give
# the first command of that trap the status 127, which must not end it, and
# the callers' local variables are gone there, so the line is made before. The
# subshell keeps the trap out of the wrapper and lets the wrapper exit 69.
agent_runtime_run_setup() ( # BINARY SETUP_PATH
  binary="$1" setup="$2" entry="${1##*/}" key="${1##*-}"
  name="${entry%-*}"
  exec >&2 2>/dev/null
  start_failed="$name: setup-start-failed key=$key operation=fork run=$setup"
  trap 'set +e; printf "%s\n" "$start_failed"' EXIT
  set -m
  (
    trap '' HUP
    log="${binary%/bin/*}/build/$name/$key.log"
    prepare() {
      agent_runtime_setup_step "$name" "$key" fetch
      if ! agent_runtime_fetch "$binary" && [ ! -x "$binary" ]; then
        agent_runtime_setup_step "$name" "$key" setup
        "$setup"
      fi
    }
    {
      if [ "${AGENT_RUNTIME_TRACE_SETUP:-0}" = 1 ] && mkdir -p -- "${log%/*}"; then
        prepare 2>&1 | tee -a -- "$log"
      else
        prepare 2>&1
      fi
    } </dev/null | (
      # TOSTOP can stop this background writer at the caller's terminal.
      trap '' TTOU
      cat 2>/dev/null || cat >/dev/null
    )
  ) 2>&1 &
  set +m
  exec 2>&1
  trap - EXIT
  wait "$!"
)

# agent_runtime_path_dependencies RUNTIME_DIR prints the `path` of every
# dependency the manifest's [dependencies] tables declare, one per line, in
# file order: `name = { path = "..." }` inline, or `path = "..."` under a
# `[dependencies.name]` table. [dev-dependencies] and [build-dependencies]
# build no shipped binary and are not read. A comment line is skipped.
agent_runtime_path_dependencies() { # RUNTIME_DIR
  awk '
    /^[[:space:]]*#/ { next }
    /^[[:space:]]*\[/ { in_deps = ($0 ~ /^[[:space:]]*\[dependencies(\.[^]]*)?\][[:space:]]*$/); next }
    in_deps && match($0, /path[[:space:]]*=[[:space:]]*"[^"]*"/) {
      s = substr($0, RSTART, RLENGTH)
      sub(/^path[[:space:]]*=[[:space:]]*"/, "", s)
      sub(/"$/, "", s)
      print s
    }
  ' "$1/Cargo.toml"
}

# agent_runtime_manifest RUNTIME_DIR PREFIX [INVENTORY] prints the manifest lines of
# RUNTIME_DIR and its path dependencies, each path under PREFIX.
agent_runtime_manifest() { # RUNTIME_DIR PREFIX [INVENTORY]
  local dir="$1" prefix="$2" inventory="${3:-}" rel paths digests row deps dep
  local -a inputs
  [ -f "$dir/Cargo.toml" ] && [ -f "$dir/Cargo.lock" ] && [ -d "$dir/src" ] ||
    refuse inputs-missing "runtime=$dir"
  [ -r "$dir/Cargo.toml" ] || refuse manifest-unreadable "path=$dir/Cargo.toml"
  # Record each crate before the full manifest reads its inputs. Incomplete
  # inventory leaves the caller to use a full key without a memo.
  if [ -n "$inventory" ]; then
    agent_runtime_key_snapshot "$dir" "$inventory" || return 1
  fi
  # One stable order whatever the filesystem returns: byte order of the
  # relative paths. Source paths are the package's own and hold no newline
  # and no backslash, so each digest line is the hex, two spaces and the path.
  paths="$(cd -- "$dir" && find src -type f | LC_ALL=C sort)" || refuse inputs-unreadable "runtime=$dir"
  inputs=(Cargo.toml Cargo.lock)
  while IFS= read -r rel; do
    [ -z "$rel" ] || inputs+=("$rel")
  done <<EOF
$paths
EOF
  digests="$(cd -- "$dir" && agent_runtime_digest_files "${inputs[@]}")" || refuse inputs-unreadable "runtime=$dir"
  [ "$(printf '%s\n' "$digests" | wc -l)" -eq "${#inputs[@]}" ] || refuse inputs-unreadable "runtime=$dir"
  case "$prefix" in
    *\\*)
      # A backslash in a declared dependency prefix keeps awk's -v escape rules.
      awk -v prefix="$prefix" '{ print prefix substr($0, 67) " " substr($0, 1, 64) }' <<<"$digests"
      ;;
    *)
      while IFS= read -r row; do
        printf '%s%s %s\n' "$prefix" "${row:66}" "${row:0:64}"
      done <<<"$digests"
      ;;
  esac
  deps="$(agent_runtime_path_dependencies "$dir")" || refuse manifest-unreadable "path=$dir/Cargo.toml"
  while IFS= read -r dep; do
    [ -n "$dep" ] || continue
    agent_runtime_manifest "$dir/$dep" "$prefix$dep/" "$inventory" || return "$?"
  done <<EOF
$deps
EOF
}

agent_runtime_key() { # RUNTIME_DIR [INVENTORY]
  local manifest key
  agent_runtime_digest </dev/null >/dev/null 2>&1 || refuse digest-tool-missing "wanted=sha256sum|shasum"
  manifest="$(agent_runtime_manifest "$1" "" "${2:-}")" || exit 1
  key="$(printf '%s\n' "$manifest" | agent_runtime_digest)" || refuse digest-failed "runtime=$1"
  [ "${#key}" -eq 64 ] || refuse digest-failed "runtime=$1 got=$key"
  printf '%s\n' "$key"
}
