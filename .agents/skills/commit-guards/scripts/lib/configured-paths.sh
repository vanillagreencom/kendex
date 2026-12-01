# shellcheck shell=bash
# Shared configured paths, exclusions, policy reads, and text walks.
# Callers disable pathname expansion with set -f. Patterns match the full
# repository-relative path; includes and exclusions use gg_path_matches.
# common.sh loads this file and supplies its diagnostics and path checks.

gg_config_path_list() { # RAW LABEL — normalized globs, space-separated, on stdout
  local raw="$1" label="$2" entry norm out=""
  # Callers run under `set -f`, so this splits on whitespace without the shell
  # expanding a glob against the work tree.
  for entry in $raw; do
    norm="$(gg_config_path "$entry" "$label")" || return 1
    out="${out:+$out }$norm"
  done
  printf '%s' "$out"
}

# Shell glob matched against the full repo-relative path (`*` crosses `/`),
# the same match every exclusion list uses. The patterns come in word-split
# and unquoted, which is what makes them globs.
gg_path_matches() { # PATH PATTERN... — 0 when some pattern matches
  local path="$1" pat
  shift
  for pat in "$@"; do
    # $pat must expand unquoted to act as a glob.
    # shellcheck disable=SC2254
    case "$path" in
      $pat) return 0 ;;
    esac
  done
  return 1
}

# Where a lane's content LIVES, derived from the same globs: each pattern's
# leading run of glob-free directories, stopping before the first globbed
# segment and before the file name. changelog.d/*/*.md roots at changelog.d.
# A pattern carrying no glob at all names one file and roots nowhere, whether
# or not that name carries a slash — naming one file is not naming the
# directory it sits in.
#
# A root is what lets a lane say "everything else under here is refused". It
# says nothing about depth — that is the pattern's own, in
# gg_path_glob_section below. Deriving the two independently and reconciling
# them by a count ensures that each additional pattern shape is checked.
GG_PATH_GLOBS=""
GG_PATH_GLOBS_SHOWN=""
GG_PATH_ROOTS=""

gg_path_glob_root() { # PATTERN — its leading run of glob-free directories on stdout
  local root="" rest="$1" seg
  while [ -n "$rest" ]; do
    seg="${rest%%/*}"
    [ "$seg" != "$rest" ] || break
    rest="${rest#*/}"
    case "$seg" in *[*?[]*) break ;; esac
    root="${root:+$root/}$seg"
  done
  printf '%s' "$root"
}

gg_load_path_globs() { # RAW-LIST LABEL KEY — fills GG_PATH_GLOBS and _SHOWN
  local raw="$1" label="$2" key="$3" pat root
  # The precondition enforces itself. Without `set -f` the failure is
  # invisible — no status, no message, just a scan over whatever the work
  # tree happens to hold — so a lane that forgot it must not run at all.
  case "$-" in
    *f*) ;;
    *) gg_fail glob-expansion "$-" "gg_load_path_globs: pathname expansion is on; the caller must run under 'set -f' or the configured globs resolve against the work tree instead of matching the index" ;;
  esac
  # The validation loop is gg_config_path_list's, in lib/common.sh: a lane
  # that reads two configured lists calls that directly, and one scoped by a
  # single list arrives here, so both go through one spelling of it.
  GG_PATH_GLOBS=""
  GG_PATH_GLOBS_SHOWN=""
  GG_PATH_GLOBS="$(gg_config_path_list "$raw" "$label")" || return 1
  [ -n "$GG_PATH_GLOBS" ] \
    || gg_fail glob-empty "$key" "$key names no path — name at least one, or drop this check from COMMIT_GUARDS_CHECKS"
  # The same list rendered for messages. Not gg_shown: %q escapes the globs
  # out of a value whose whole purpose is to be typed back into a settings
  # file, so a remedy would name a path that cannot exist. gg_scrubbed keeps
  # the bytes and replaces only what a terminal would act on.
  GG_PATH_GLOBS_SHOWN="$(gg_scrubbed "$GG_PATH_GLOBS")"
  GG_PATH_ROOTS=""
  for pat in $GG_PATH_GLOBS; do
    case "$pat" in
      *[*?[]*) ;;
      *) continue ;;
    esac
    root="$(gg_path_glob_root "$pat")" || return 1
    [ -n "$root" ] || continue
    case " $GG_PATH_ROOTS " in
      *" $root "*) ;;
      *) GG_PATH_ROOTS="${GG_PATH_ROOTS:+$GG_PATH_ROOTS }$root" ;;
    esac
  done
}

gg_path_segments() { # PATH — how many `/`-separated segments it has
  local rest="$1" n=1
  while [ "${rest#*/}" != "$rest" ]; do
    rest="${rest#*/}"
    n=$((n + 1))
  done
  printf '%s' "$n"
}

# Where a configured glob PLACES a path: the directory it sits in, taken only
# from a pattern that reaches the same depth. A pattern is
# <root...>/<section>/<name>, so its own last two segments say where the
# section sits — and a path deeper or shallower than the pattern is not one
# that pattern places, however readily `*` crossing `/` lets it match.
#
# The depth comes from the pattern rather than from a count applied after the
# root. A two-glob pattern places a path at its own depth and not one a
# directory deeper; a pattern whose section segment is literal narrows the
# same tree to that one section and still places entries in it; a pattern
# with a glob in the middle places whatever reaches ITS depth. An additional pattern
# shape is answered by the pattern, not by another rule beside this one.
gg_path_glob_section() { # PATH — sets GG_PATH_SECTION and GG_PATH_PLACER, empty when nothing places it
  local path="$1" dir
  GG_PATH_SECTION=""
  GG_PATH_PLACER=""
  # One segment is a bare file name: it sits in no directory, so no pattern
  # can place it under a section.
  case "$path" in */*) ;; *) return 0 ;; esac
  # shellcheck disable=SC2086
  gg_path_placer "$path" $GG_PATH_GLOBS || return 0
  dir="${path%/*}"
  GG_PATH_SECTION="${dir##*/}"
}

# The first PATTERN that matches PATH at the pattern's own depth, in
# GG_PATH_PLACER. `*` crossing `/` lets a pattern match a path deeper than
# itself, and that path is not one the pattern names.
gg_path_placer() { # PATH PATTERN... — 0 when some pattern places PATH
  local path="$1" pat have=""
  shift
  GG_PATH_PLACER=""
  for pat in "$@"; do
    # $pat must expand unquoted to act as a glob.
    # shellcheck disable=SC2254
    case "$path" in
      $pat) ;;
      *) continue ;;
    esac
    # Counted only once a pattern matches: a caller walks the whole index.
    [ -n "$have" ] || have="$(gg_path_segments "$path")"
    [ "$(gg_path_segments "$pat")" -eq "$have" ] || continue
    GG_PATH_PLACER="$pat"
    return 0
  done
  return 1
}

gg_matches_path_glob() { # PATH — 0 when some configured glob matches the full path
  # The loaded list, matched by the one spelling in lib/common.sh.
  # shellcheck disable=SC2086
  gg_path_matches "$1" $GG_PATH_GLOBS
}

# git calls a blob binary when a NUL byte falls in its leading bytes, and the
# --cached scans skip such a blob — `git grep -I` drops it with no status and
# no stderr. A lane walking configured paths makes the same judgement here so
# it can count the path as unmeasured, rather than fold an unread blob into a
# clean total.
GG_BINARY_SAMPLE=8000
gg_blob_is_binary() { # FILE LABEL — 0 when a NUL falls in the leading bytes
  local total stripped
  total="$(head -c "$GG_BINARY_SAMPLE" -- "$1" | wc -c)" \
    || gg_fail content-sample "$2:$?" "could not sample $(gg_shown "$2") to classify its content"
  stripped="$(head -c "$GG_BINARY_SAMPLE" -- "$1" | LC_ALL=C tr -d '\000' | wc -c)" \
    || gg_fail content-sample "$2:$?" "could not sample $(gg_shown "$2") to classify its content"
  [ "$((total))" -ne "$((stripped))" ]
}

# --- one walk over the configured paths -------------------------------------
# The lanes scoped by a configured path list share this walk: the `ls-files
# -s` records, the glob match, and the shapes at a configured path that are
# not the content the lane measures — a symlink, a submodule gitlink, and a
# blob git would call binary. Each of those is a path a `--cached` scan drops
# with NO status and NO stderr, so a lane that let one through would print a
# clean verdict over content it never read. Each is counted here as
# unmeasured, apart from the clean total, in GG_WALK_SKIPPED.
#
# Needs gg_tmpdir and the configured globs already loaded, and the excludes
# list where the lane has one — an empty list excludes nothing. ON_FILE runs
# in the caller's own shell, as `ON_FILE PATH BLOBFILE SHA`, so it may set
# the caller's counters.
#
# The tally is of PATHS, which is what the verdict line claims — and one path
# reaches the sniff once per scan that lists it, so a check running several
# lanes over overlapping pathspecs meets the same unreadable blob several
# times. $GG_TMP/skipped.z is the per-walk dedupe record, NUL-delimited so
# a path holding any byte but NUL round-trips exactly; a repeat is neither
# recorded again nor counted again, and the reason it carries is the first
# one it was given. The file lives beside the counter and is emptied wherever
# the counter is reset, so the two always describe the same run.
GG_WALK_SKIPPED=0

# A passing verdict carries the skipped count, not a line per path, which
# would bury the lane that failed; md-refs' --verbose sets GG_VERBOSE to print
# them. $GG_TMP/skips.z keeps every skip for the run, never emptied per walk.
GG_VERBOSE=0

gg_skip_seen() { # PATH — 0 when this walk already counted this path
  local seen
  [ -s "$GG_TMP/skipped.z" ] || return 1
  while IFS= read -r -d '' seen; do
    if [ "$seen" = "$1" ]; then
      return 0
    fi
  done <"$GG_TMP/skipped.z"
  return 1
}

gg_note_skip() { # PATH CODE EXPLANATION — a matched path this scan cannot measure
  if gg_skip_seen "$1"; then
    return 0
  fi
  printf '%s\0' "$1" >>"$GG_TMP/skipped.z"
  printf '%s\0%s\0%s\0' "$1" "$2" "$3" >>"$GG_TMP/skips.z"
  [ "$GG_VERBOSE" -eq 0 ] || gg_message unmeasured "$1:$2" "$3"
  GG_WALK_SKIPPED=$((GG_WALK_SKIPPED + 1))
}

gg_read_blob() { # SHA PATH NOUN — the blob's bytes into $GG_TMP/blob
  git cat-file blob "$1" >"$GG_TMP/blob" 2>"$GG_TMP/blob.err" \
    || gg_fail_cause blob-read "$2:$1" "$GG_TMP/blob.err" "cannot read blob $1 for $(gg_shown "$2") — refusing to skip an unread $3"
}

gg_index_entry_is_skipped() { # RECORD — git ls-files -t marks skip-worktree with S
  [[ "$1" == 'S '* ]]
}

gg_collect_index() { # [DECISION_DIR] — collect eligible tuples and, for md-refs, the resolver inventories
  # md-refs collects the inventories before selecting Markdown, then both
  # citing-file walks consume this same view of the index.
  [ ! -e "$GG_TMP/index-eligible.z" ] || return 0
  local decision_dir="${1:-}" rec f mode rest sha
  # git ls-files would emit one record per stage for an unmerged path.
  gg_require_merged_index
  git ls-files -tsz >"$GG_TMP/index.z" 2>"$GG_TMP/dependency.err" \
    || gg_fail_cause index-read "$?" "$GG_TMP/dependency.err" "git ls-files failed"
  GG_INDEX_HAS_SKIP_WORKTREE=0
  GG_INDEX_DECISION_DIR_TRACKED=0
  GG_INDEX_DECISION_INDEX_OID=""
  while IFS= read -r -d '' rec; do
    # Record shape: "<tag> <mode> <sha> <stage>\t<path>".
    f="${rec#*"$GG_TAB"}"
    if [ -n "$decision_dir" ]; then
      printf '%s\n' "$f" >&3
      case "$f" in
        "$decision_dir" | "$decision_dir"/*) GG_INDEX_DECISION_DIR_TRACKED=1 ;;
      esac
    fi
    if gg_index_entry_is_skipped "$rec"; then
      GG_INDEX_HAS_SKIP_WORKTREE=1
      if [ -n "$decision_dir" ]; then
        case "$f" in *$'\n'*) ;; *) printf '%s\n' "$f" >&4 ;; esac
      fi
      continue
    fi
    rec="${rec#* }"
    mode="${rec%% *}"
    rest="${rec#* }"
    sha="${rest%% *}"
    if [ -n "$decision_dir" ] && [ "$f" = "$decision_dir/INDEX.md" ]; then
      GG_INDEX_DECISION_INDEX_OID="$sha"
    fi
    printf '%s\0%s\0%s\0' "$f" "$mode" "$sha"
  done <"$GG_TMP/index.z" >"$GG_TMP/index-eligible.z" 3>"$GG_TMP/tracked" 4>"$GG_TMP/sparse"
}

gg_walk_configured_paths() { # NOUN UNREAD-NOUN ON_FILE
  local noun="$1" unread="$2" on_file="$3" f mode sha
  GG_WALK_SKIPPED=0
  GG_WALK_SRC=""
  : >"$GG_TMP/skipped.z"
  gg_collect_index
  while IFS= read -r -d '' f && IFS= read -r -d '' mode && IFS= read -r -d '' sha; do
    gg_matches_path_glob "$f" || continue
    gg_is_excluded "$f" && continue
    case "$mode" in
      120000)
        gg_note_skip "$f" symlink "tracked as a symlink, not $noun"
        continue
        ;;
      160000)
        gg_note_skip "$f" gitlink "tracked as a submodule gitlink, not $noun"
        continue
        ;;
    esac
    gg_read_blob "$sha" "$f" "$unread"
    if gg_blob_is_binary "$GG_TMP/blob" "$f"; then
      gg_note_skip "$f" binary "binary content, not $noun"
      continue
    fi
    "$on_file" "$f" "$GG_TMP/blob" "$sha"
  done <"$GG_TMP/index-eligible.z"
}

# The diff walks share selection and blob classification across lanes.
#
# GG_WALK_RENAMES is the one statement of the walks' rename policy; a lane
# sets it before walking, and gg_walk_diff_flags turns it into diff flags.
#   exact    the default. Renames are found at exact content only and the
#            filter keeps A, M and T: a pure move adds no content and is
#            dropped, and a move with changed bytes arrives as an addition,
#            read whole. At any lower similarity a renamed file that also
#            changed would be one R record the filter drops, and the change
#            would arrive unjudged. GG_WALK_SRC stays empty.
#   off      renames are not paired, so every move arrives as an addition
#            at its new path, an unchanged move included: for a lane whose
#            verdict depends on the path, so a file moved unedited from
#            outside the lane's globs is judged where it arrives. No
#            similarity is computed, so the walk reads no blob outside the
#            lane's globs, which a partial clone may not hold. GG_WALK_SRC
#            stays empty. md-type sets it through lib/md-scope.sh's
#            GG_MD_RENAMES.
GG_WALK_RENAMES=exact
GG_WALK_SRC=""
GG_WALK_META=""
GG_WALK_PATH=""

# The diff flags the walk mode selects, into GG_WALK_DIFF.
gg_walk_diff_flags() {
  case "$GG_WALK_RENAMES" in
    exact) GG_WALK_DIFF=(--find-renames=100% --diff-filter=AMT) ;;
    off) GG_WALK_DIFF=(--no-renames --diff-filter=AMT) ;;
    *) gg_fail walk-renames "$GG_WALK_RENAMES" "GG_WALK_RENAMES is exact or off." ;;
  esac
}

# One record of a diff walk's raw.z from stdin, whichever diff produced it,
# into GG_WALK_META, GG_WALK_SRC and GG_WALK_PATH; 1 past the last record.
# --raw -z alternates "meta NUL path NUL", meta being
# ":srcmode dstmode srcsha dstsha status"; a rename's or a copy's record
# carries its source path before its destination. A caller that already read
# the metadata passes it as the first argument. One reader, so no scope
# classifies the same record two ways or pairs a move another scope leaves
# unpaired.
gg_walk_read_record() {
  if [ $# -ne 0 ]; then
    GG_WALK_META="$1"
  else
    IFS= read -r -d '' GG_WALK_META || return 1
  fi
  IFS= read -r -d '' GG_WALK_PATH \
    || gg_fail walk-record "$GG_WALK_META" "A diff record carries no path."
  GG_WALK_SRC=""
  case "$GG_WALK_META" in
    *" R"[0-9]* | *" C"[0-9]*)
      GG_WALK_SRC="$GG_WALK_PATH"
      IFS= read -r -d '' GG_WALK_PATH \
        || gg_fail walk-record "$GG_WALK_SRC" "A rename or copy record carries no destination path."
      ;;
  esac
}

# The records in $GG_TMP/raw.z, each selected file handed to the callback.
gg_walk_raw_records() { # NOUN ON_FILE — callback receives PATH BLOBFILE SHA
  while gg_walk_read_record; do
    gg_walk_raw_record "$@"
  done <"$GG_TMP/raw.z"
}

gg_walk_raw_record() { # NOUN ON_FILE — one record already read into GG_WALK_*
  local noun="$1" on_file="$2" f="$GG_WALK_PATH" dstmode dstsha
  gg_matches_path_glob "$f" || return 0
  gg_is_excluded "$f" && return 0
  set -- $GG_WALK_META
  dstmode="$2"
  dstsha="$4"
  case "$dstmode" in
    120000)
      gg_note_skip "$f" symlink "tracked as a symlink, not $noun"
      return 0
      ;;
    160000)
      gg_note_skip "$f" gitlink "tracked as a submodule gitlink, not $noun"
      return 0
      ;;
  esac
  gg_read_blob "$dstsha" "$f" "$noun file"
  if gg_blob_is_binary "$GG_TMP/blob" "$f"; then
    gg_note_skip "$f" binary "binary content, not $noun"
    return 0
  fi
  "$on_file" "$f" "$GG_TMP/blob" "$dstsha"
}

# The staged changes' records into $GG_TMP/raw.z, renames as GG_WALK_RENAMES
# selects them.
gg_walk_staged_raw() {
  gg_require_merged_index
  gg_walk_diff_flags
  git -c diff.renames=true diff --cached --raw --no-abbrev -z "${GG_WALK_DIFF[@]}" >"$GG_TMP/raw.z" \
    || gg_fail staged-collect "$?" "could not collect the staged changes (git diff --cached --raw failed)"
}

# The staged changes, renames as GG_WALK_RENAMES selects them.
gg_walk_staged_paths() { # NOUN ON_FILE — callback receives PATH BLOBFILE SHA
  local noun="$1" on_file="$2"
  GG_WALK_SKIPPED=0
  : >"$GG_TMP/skipped.z"
  gg_walk_staged_raw
  gg_walk_raw_records "$noun" "$on_file"
}

# The diff range a scope kind names, byte-ceiling's dot conventions exactly:
# `base` is three dots, what the branch adds over the ancestor it and REF
# share, which is what CI asks of a pull request; `against` is two dots, what
# landing this would do to REF's own tree, which is what a push asks. The ref
# is resolved here so a scope naming no commit refuses loudly rather than
# selecting an empty set and reporting it clean.
# The out-variable is never named `built`: a caller passing that name would
# have this function's own local answered instead of its own, and both callers
# below spell theirs `range`.
gg_diff_range() { # VAR KIND REF — VAR gets the diff range
  local __v="$1" kind="$2" ref="$3" dots="" built=""
  case "$kind" in
    base) dots="..." ;;
    against) dots=".." ;;
    *) gg_fail range-kind "$kind" "The range scope is base or against." ;;
  esac
  git rev-parse --verify --quiet "$ref^{commit}" >/dev/null 2>&1 \
    || gg_fail range-ref "$ref" "The range ref does not name a commit."
  built="$ref$dots"HEAD
  eval "$__v=\$built"
}

# The same walk over a commit range instead of the index, for a caller that
# stages nothing: a push, where the branch's own state is what a replay left
# and no index diff describes it. RANGE is gg_diff_range's answer, so the
# dots and the ref's validity are settled before this runs. Renames are
# selected as GG_WALK_RENAMES says, as in the staged walk.
gg_walk_range_paths() { # RANGE NOUN ON_FILE — callback receives PATH BLOBFILE SHA
  local range="$1" noun="$2" on_file="$3"
  GG_WALK_SKIPPED=0
  : >"$GG_TMP/skipped.z"
  gg_walk_diff_flags
  git -c diff.renames=true diff --raw --no-abbrev -z "${GG_WALK_DIFF[@]}" "$range" >"$GG_TMP/raw.z" \
    || gg_fail range-collect "$range:$?" "could not collect the changes over $range (git diff --raw failed)"
  gg_walk_raw_records "$noun" "$on_file"
}

# --- exclusion list: pattern<TAB>reason, reason mandatory --------------------
GG_EXCLUDE_PATTERNS=()
# shellcheck source=generated-paths.sh
source "${BASH_SOURCE[0]%/*}/generated-paths.sh"

# The scans read the INDEX, so policy files come from the index and nowhere
# else: staged edits to one govern staged scans, and a sparse checkout that
# omits the tracked file from disk still applies it. A path the index does not
# carry is ABSENT — whether it is staged for deletion or was never tracked,
# the commit carries no such file. Every caller is a policy that can only
# loosen a verdict (an excludes list, the render inventory, a tighten-only
# baseline), and a worktree file nobody staged would hold the commit to rows
# it does not carry, so the worktree copy is not read here at all.
#
# The index probe reserves one status for its one expected answer and routes
# every other status through gg_fail: a probe git could not answer must not be
# read as "untracked", which would judge the commit against looser policy than
# the index carries, and say nothing while doing it.
gg_policy_content() { # FILE [require-in-cone] — content on stdout; 1 = absent, 3 = skip-worktree when required
  local file="$1" status=0 row
  # :(literal) — a path spelling a glob (`*`, `?`, `[`) must match itself in
  # the index, never whatever the glob happens to reach.
  row="$(git ls-files -t --error-unmatch -- ":(literal)$file" 2>/dev/null)" || status=$?
  case "$status" in
    0)
      if [ "${2:-}" = require-in-cone ] && gg_index_entry_is_skipped "$row"; then return 3; fi
      # `:0:`, never a bare `:$file`: git reads a leading `0:` through `3:` in
      # the path as the stage selector, so a policy file named `0:excludes`
      # would resolve to whatever blob sits at `excludes`.
      git show ":0:$file" || gg_fail index-copy "$file" "could not read the staged copy of $(gg_shown "$file")"
      return 0
      ;;
    1) return 1 ;;
    *) gg_fail index-query "$file:$status" "could not query the index for $(gg_shown "$file") (git ls-files exit $status); refusing to treat it as untracked" ;;
  esac
}

# The render inventory gg_is_excluded consults, read from the index through
# gg_policy_content. An absent inventory is an empty one: a project whose
# items are all in-place has no renders to record, and excluding nothing keeps
# every tracked file scanned.
#
# An unread or malformed one is the refresh owner's to repair, not the
# committer's: kendex refresh in the main checkout writes it, and kendex's own
# inventory test proves it where the catalog is built. A gate given one cannot
# tell a render from the committer's own file, so it excludes nothing, judges
# everything, and reports its findings as warnings through gg_inventory_verdict
# rather than block the commit on a render's defect. A reader that answers
# what a path IS, rather than gating, passes `refuse` and keeps the refusal.
#
# GG_RENDER_INVENTORY is none for a lane that consults no inventory, deferred
# for one that reads it at the first path a walk selects, loaded once read,
# and unread once a read or a load failed. A deferred lane whose walk selects
# nothing never reads it, so a commit that gives the lane nothing to judge
# never hears about the inventory.
GG_RENDER_INVENTORY=none
gg_load_render_inventory() { # [refuse] — sets GENERATED_PATHS
  local inventory status=0 refuse="${1-}"
  # A walk calls this with its record file on stdin: nothing here may read it.
  inventory="$(gg_policy_content .kendex-generated.json </dev/null)" || status=$?
  case "$status" in
    0) ;;
    1) inventory='[]' ;;
    *)
      [ "$refuse" != refuse ] \
        || gg_fail inventory-read "$status" "refusing to run on an unread render inventory: .kendex-generated.json (exit $status, cause above)"
      gg_render_inventory_unread "read:$status"
      return 0
      ;;
  esac
  status=0
  generated_paths_load "$inventory" || status=$?
  if [ "$status" -ne 0 ]; then
    [ "$refuse" != refuse ] || exit 2
    gg_render_inventory_unread "load:$status"
    return 0
  fi
  GG_RENDER_INVENTORY=loaded
}

gg_render_inventory_unread() { # CAUSE — the inventory read failed; the loader's diagnostic is above
  GENERATED_PATHS=""
  GG_RENDER_INVENTORY=unread
  gg_message inventory-unread "$1" "The render inventory .kendex-generated.json could not be read, so this lane cannot tell a render from your own file and excludes none.
Its findings are warnings until the inventory is repaired: run kendex refresh in the main checkout and stage the inventory with the renders, or report it with kendex report." >&2
}

# The verdict of a gate that found VIOLATIONS. Under an unread inventory some
# may sit in renders the committer does not own, so at commit and push they
# warn and the gate passes; otherwise the gate blocks. Under a non-empty CI or
# GITHUB_ACTIONS they still block: CI is the gate that admits the change, and
# an inventory unread there, by a missing or old jq or a malformed file, is
# repaired before admission rather than admit findings nobody classified.
gg_inventory_verdict() { # VIOLATIONS — exits 0 under an unread inventory outside CI, else 1
  [ "$1" -gt 0 ] || return 0
  if [ "$GG_RENDER_INVENTORY" = unread ] && [ -z "${CI:-}" ] && [ -z "${GITHUB_ACTIONS:-}" ]; then
    gg_message owner-unknown "$1" "The findings above are warnings: the render inventory is unread, so they may sit in files kendex renders."
    exit 0
  fi
  exit 1
}

# Shell glob matched against the full repo-relative path (`*` crosses `/`);
# blank lines and `#` comments are ignored; a pattern without a reason is a
# config error. A missing file is an empty list. A `!` pattern CARVES its
# matches back into the scanned set and beats every exclusion row whatever the
# order (../../SKILL.md § Configuration). A row naming a path that begins
# with `!` escapes it as `\!foo`, which stays an exclusion.
gg_load_excludes() { # FILE — fills GG_EXCLUDE_PATTERNS and GG_EXCLUDE_CARVES
  local file="$1" line lineno pat reason carve content status=0 availability=""
  GG_EXCLUDE_PATTERNS=()
  GG_EXCLUDE_CARVES=()
  # The read runs in a command substitution, so a gg_fail inside
  # it dies in that SUBSHELL and arrives here as a status. Only status 1 is
  # the answer "the commit has no such file" (an empty list); anything else
  # is the failed measurement that already named itself on stderr, and
  # reading it as an empty list would let the gate run on no policy at all.
  # md-refs applies its sparse content boundary to its exclusion policy too.
  [ "${GG_CHECK:-}" != md-refs ] || availability=require-in-cone
  content="$(gg_policy_content "$file" "$availability")" || status=$?
  case "$status" in
    0) ;;
    1) return 0 ;;
    3) gg_fail exclusion-skip-worktree "$file" "Include $(gg_shown "$file") in the sparse checkout so md-refs can read its exclusion policy." ;;
    *) gg_fail exclusion-read "$file:$status" "refusing to run on an unread exclusion list: $(gg_shown "$file") (exit $status, cause above)" ;;
  esac
  lineno=0
  while IFS= read -r line || [ -n "$line" ]; do
    lineno=$((lineno + 1))
    case "$line" in
      "" | "#"*) continue ;;
    esac
    pat="${line%%"$GG_TAB"*}"
    reason="${line#*"$GG_TAB"}"
    if [ "$pat" = "$line" ] || [ -z "$pat" ] || [ -z "$reason" ]; then
      gg_fail exclusion-reason "$file:$lineno" "An exclusion needs a pattern and a reason separated by a tab."
    fi
    case "$pat" in
      "!"*)
        carve="${pat#!}"
        [ -n "$carve" ] \
          || gg_fail exclusion-carve "$file:$lineno" "A carve needs a pattern after its exclamation mark."
        GG_EXCLUDE_CARVES+=("$carve")
        ;;
      *) GG_EXCLUDE_PATTERNS+=("$pat") ;;
    esac
  done <<<"$content"
}

gg_is_excluded() { # PATH — 0 when an exclusion glob matches and no `!` row carves it back
  case "$GG_RENDER_INVENTORY" in
    none | loaded | unread) ;;
    deferred) gg_load_render_inventory ;;
    *) gg_fail render-inventory-state "$GG_RENDER_INVENTORY" "gg_is_excluded: the render inventory state is none, deferred, loaded or unread" ;;
  esac
  # The loaded lists, matched by the one spelling above. Guarded expansion: an
  # empty array is an unbound variable under Bash 3.2 with set -u.
  generated_path_contains "$1" \
    || gg_path_matches "$1" ${GG_EXCLUDE_PATTERNS[@]+"${GG_EXCLUDE_PATTERNS[@]}"} || return 1
  ! gg_path_matches "$1" ${GG_EXCLUDE_CARVES[@]+"${GG_EXCLUDE_CARVES[@]}"}
}
