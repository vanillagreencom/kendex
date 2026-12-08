#!/usr/bin/env bash
# The proof for tools/rust-reads: one row per source shape the reader
# resolves or declines, each a checkout holding one crate and one source
# file; the required members of this repository's own read set; the reads
# that cannot happen; and a control, a copy of the reader with one rule
# removed, turning its row red.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE

ROOT="$(git rev-parse --show-toplevel)"
READS="$ROOT/tools/rust-reads"
mkdir -p "$ROOT/tmp"
TMP="$(mktemp -d)" || exit 2
trap 'rm -rf -- "${TMP:?}"' EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf '  ok    %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf '  FAIL  %s\n        %s\n' "$1" "${2:-}"; }

W="$TMP/repo"

# A checkout with one crate, crates/demo, and FILE holding SOURCE, whose `\n`
# is a newline.
seed_world() { # FILE SOURCE
  rm -rf -- "${W:?}"
  mkdir -p "$W/crates/demo/src" "$(dirname "$W/$1")"
  printf '[package]\nname = "demo"\n' >"$W/crates/demo/Cargo.toml"
  printf '%b\n' "$2" >"$W/$1"
}

run_reads() { # [READER] — sets OUT and RC; the rows but build as KIND:PATH, joined by ;
  local out
  OUT=""
  RC=0
  out="$(cd "$W" && "${1:-$READS}" 2>&1)" || RC=$?
  OUT="$(printf '%s\n' "$out" | grep -v '^build	' | tr '\t' ':' | paste -sd ';' -)" || OUT=""
}

checkout_field_rows() {
  local scoped path
  seed_world crates/demo/src/lib.rs ''
  cat >"$W/crates/demo/src/lib.rs" <<'RS'
struct Gated {
    #[cfg(test)]
    fixture: Option<&'static str>,
}
impl Gated {
    fn live() -> &'static str {
        include_str!("../../../after-struct.txt")
    }
    fn create() -> Self {
        Self {
            #[cfg(test)]
            fixture: Some(include_str!("../../../test-only.txt")),
        }
    }
}
const AFTER: &str = include_str!("../../../after-literal.txt");
mod comment_carry;
mod string_carry;
mod raw_carry;
mod escape_carry;

// This test module follows UTF-8 text — 東京・大阪・京都 — 🍣 and 🦀.
// The module still starts on the same line boundary as an ordinary test.
#[cfg(test)]
mod unicode_tests;
RS
  printf 'const FIXTURE: &str = include_str!("../../../unicode-test-only.txt");\n' >"$W/crates/demo/src/unicode_tests.rs"
  # Each holds a test-gated item with an unclosed brace inside a comment or
  # literal that spans lines, then a production include the item would mask
  # were it read as code. The raw string holds a `"` without its hashes and
  # the plain string an escaped `\"`, so a reader that closes either early
  # reads the gated item as code.
  cat >"$W/crates/demo/src/comment_carry.rs" <<'RS'
impl S {
    /* outer /* inner */
    #[cfg(test)]
    fn old() {
    */
    pub fn live() -> &'static str { include_str!("../../../after-comment.txt") }
}
RS
  cat >"$W/crates/demo/src/string_carry.rs" <<'RS'
impl S {
    const OLD: &str = "
    #[cfg(test)]
    fn old() {
    ";
    pub fn live() -> &'static str { include_str!("../../../after-string.txt") }
}
RS
  cat >"$W/crates/demo/src/raw_carry.rs" <<'RS'
impl S {
    const OLD: &str = r#"
    "
    #[cfg(test)]
    fn old() {
    "
    "#;
    pub fn live() -> &'static str { include_str!("../../../after-raw.txt") }
}
RS
  cat >"$W/crates/demo/src/escape_carry.rs" <<'RS'
impl S {
    const OLD: &str = "a \" b\
    #[cfg(test)]
    fn old() {\
    \" c";
    pub fn live() -> &'static str { include_str!("../../../after-escape.txt") }
}
RS
  printf '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2024"\n' >"$W/crates/demo/Cargo.toml"
  printf '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n' >"$W/Cargo.toml"
  mkdir -p "$W/crates/cli/src" "$W/crates/cli/tests"
  cat >"$W/crates/cli/Cargo.toml" <<'TOML'
[package]
name = "kendex-cli"
version = "0.1.0"
edition = "2024"
[dependencies]
demo = { path = "../demo" }
TOML
  printf 'fn main() {}\n' >"$W/crates/cli/src/main.rs"
  printf '#[test]\nfn smoke() {}\n' >"$W/crates/cli/tests/cli_smoke.rs"
  touch "$W/after-struct.txt" "$W/after-literal.txt" "$W/test-only.txt" "$W/unicode-test-only.txt" \
    "$W/after-comment.txt" "$W/after-string.txt" "$W/after-raw.txt" "$W/after-escape.txt"
  scoped="$("$READS" --cli-smoke --ci-targets "$W")" || { bad "checkout field reads are readable"; return; }
  for path in after-struct.txt after-literal.txt after-comment.txt after-string.txt after-raw.txt after-escape.txt; do
    if grep -qxF $'checkout-include\t'"$path" <<<"$scoped"; then
      ok "checkout keeps the production include in $path"
    else
      bad "checkout keeps the production include in $path"
    fi
  done
  if ! grep -qxF $'checkout-include\ttest-only.txt' <<<"$scoped" &&
     grep -qxF $'target\ttest-only.txt\tdemo\tlib\tdemo' <<<"$scoped"; then
    ok "the gated literal field still has a test reader"
  else
    bad "the gated literal field still has a test reader"
  fi
  if ! grep -qxF $'checkout-include\tunicode-test-only.txt' <<<"$scoped" &&
     grep -qxF $'target\tunicode-test-only.txt\tdemo\tlib\tdemo' <<<"$scoped"; then
    ok "UTF-8 before a gated module preserves its test-only reader"
  else
    bad "UTF-8 before a gated module preserves its test-only reader"
  fi
}
checkout_field_rows
if [ "${1-}" = --checkout-field-reads ]; then
  printf '\npass: %d   fail: %d\n' "$PASS" "$FAIL"
  [ "$FAIL" -eq 0 ]
  exit
fi

# LABEL|FILE|SOURCE|ROWS — ROWS is every row the reader prints, in its order.
SHAPES='an include_str! literal resolves against the including file|crates/demo/src/lib.rs|const A: &str = include_str!("../../../docs/a.md");|include:docs/a.md
an include_bytes! literal resolves the same way|crates/demo/src/lib.rs|const A: &[u8] = include_bytes!("assets/logo.png");|include:crates/demo/src/assets/logo.png
a literal on the line after the parenthesis counts|crates/demo/src/lib.rs|const A: &str = include_str!(\n    "../../../docs/split.md"\n);|include:docs/split.md
an include climbing out of the checkout names nothing|crates/demo/src/lib.rs|const A: &str = include_str!("../../../../outside.md");|
a concat! literal joins the manifest directory|crates/demo/src/lib.rs|const S: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/src/bindings.ts");|manifest:ui/src/bindings.ts:crates/demo/Cargo.toml
a .join literal joins the manifest directory|crates/demo/src/lib.rs|let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../README.md");|manifest:README.md:crates/demo/Cargo.toml
a chain across lines that goes on with a non-literal prints its directory and the root|crates/demo/src/lib.rs|let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))\n    .join("../../docs/legal")\n    .join(name);|manifest:.:crates/demo/Cargo.toml;manifest:docs/legal:crates/demo/Cargo.toml
a format! argument leaves the read unfollowed|crates/demo/tests/t.rs|let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../{SCRIPT}"));|manifest:.:crates/demo/Cargo.toml;manifest:crates/demo:crates/demo/Cargo.toml
a non-literal concat! argument leaves the read unfollowed|crates/demo/src/lib.rs|const S: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs", SUFFIX);|manifest:.:crates/demo/Cargo.toml;manifest:docs:crates/demo/Cargo.toml
consecutive literal joins resolve together|crates/demo/tests/t.rs|let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join("docs/b.md");|manifest:docs/b.md:crates/demo/Cargo.toml
a chain stopping at the checkout root prints the root|crates/demo/tests/t.rs|let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");|manifest:.:crates/demo/Cargo.toml
the manifest directory alone is the crate|crates/demo/tests/t.rs|let dir = Path::new(env!("CARGO_MANIFEST_DIR"));|manifest:crates/demo:crates/demo/Cargo.toml
a file deeper in the crate still joins its manifest directory|crates/demo/src/deep/mod.rs|let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/x.tsv");|manifest:crates/demo/tests/fixtures/x.tsv:crates/demo/Cargo.toml
a file outside every crate reads no manifest directory|crates/loose.rs|let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("x"); const A: &str = include_str!("../docs/c.md");|include:docs/c.md
two reads of one path print one row|crates/demo/src/lib.rs|const A: &str = include_str!("../../../docs/a.md");\nconst B: &str = include_str!("../../../docs/a.md");|include:docs/a.md
source reading nothing prints nothing|crates/demo/src/lib.rs|fn main() {}|'

echo "=== each source shape resolves to its rows ==="
before=$((PASS + FAIL))
while IFS='|' read -r label file source rows; do
  [ -n "$label" ] || continue
  seed_world "$file" "$source"
  run_reads
  [ "$RC" -eq 0 ] && [ "$OUT" = "$rows" ] && ok "$label" || bad "$label" "rc=$RC want=$rows out=$OUT"
done <<<"$SHAPES"
[ "$((PASS + FAIL))" -gt "$before" ] || { echo "no row was asserted: the source shapes" >&2; exit 2; }

echo "=== this repository's own reads carry the files its crates are known to read ==="
# Required members, one per shape the tree holds: a floor on the extractor,
# which a reader that lost a shape falls through. What is read beyond them
# is not held here.
OUT="$(cd "$ROOT" && "$READS" | tr '\t' ':')" || { bad "the repository's own reads are readable" "rc=$?"; OUT=""; }
for member in include:docs/authoring/README.md manifest:docs/legal:crates/core/Cargo.toml manifest:README.md:crates/core/Cargo.toml manifest:skills:crates/core/Cargo.toml; do
  grep -qFx -- "$member" <<<"$OUT" &&
    ok "the repository's reads carry $member" ||
    bad "the repository's reads carry $member" "the extractor is broken for that shape: $OUT"
done

echo "=== a read that cannot run is never an empty set ==="
seed_world crates/demo/src/lib.rs 'fn main() {}'
REAL_FIND="$(command -v find)"
mkdir -p "$TMP/fake-bin"
cat >"$TMP/fake-bin/find" <<SH
#!/usr/bin/env bash
case "\$*" in *'*.rs'*) exit 1 ;; esac
exec "$REAL_FIND" "\$@"
SH
chmod +x "$TMP/fake-bin/find"
OUT=""
RC=0
OUT="$(cd "$W" && PATH="$TMP/fake-bin:$PATH" "$READS" 2>&1)" || RC=$?
[ "$RC" -eq 2 ] && [ "$OUT" = "rust-reads: unreadable=crates" ] && ok "a failed source walk exits 2 naming crates" || bad "a failed source walk exits 2 naming crates" "rc=$RC out=$OUT"
# crates/ with source and no manifest is refused; the control drops the rule.
rm -f -- "$W/crates/demo/Cargo.toml"
run_reads
[ "$RC" -eq 2 ] && [ "$OUT" = "rust-reads: unreadable=crates" ] && ok "a crates/ holding no crate exits 2 naming crates" || bad "a crates/ holding no crate exits 2 naming crates" "rc=$RC out=$OUT"
sed 's/ || \[ -z "\$manifests" \]; then$/; then/' "$READS" >"$TMP/rust-reads-crateless"
chmod +x "$TMP/rust-reads-crateless"
run_reads "$TMP/rust-reads-crateless"
! cmp -s "$READS" "$TMP/rust-reads-crateless" && [ "$RC" -eq 0 ] &&
  ok "control: a crates/ holding no crate exits 2, with that rule removed" ||
  bad "control: a crates/ holding no crate exits 2, with that rule removed" "rc=$RC out=$OUT"
rm -rf -- "${W:?}/crates"
run_reads
[ "$RC" -eq 2 ] && [ "$OUT" = "rust-reads: unreadable=crates" ] && ok "a checkout with no crates/ exits 2 naming it" || bad "a checkout with no crates/ exits 2 naming it" "rc=$RC out=$OUT"
OUT=""
RC=0
OUT="$("$READS" "$TMP/absent" 2>&1)" || RC=$?
[ "$RC" -eq 2 ] && [ "$OUT" = "rust-reads: unreadable=$TMP/absent" ] && ok "an absent root exits 2 naming it" || bad "an absent root exits 2 naming it" "rc=$RC out=$OUT"
OUT=""
RC=0
OUT="$("$READS" one two 2>&1)" || RC=$?
[ "$RC" -eq 2 ] && [[ "$OUT" == "rust-reads: usage="* ]] && ok "a second argument is refused with the usage line" || bad "a second argument is refused with the usage line" "rc=$RC out=$OUT"

echo "=== CLI smoke compiled scope retains its inputs and excludes other targets ==="
# Cargo metadata and the real CLI target produce this scope. The default
# workspace rows remain available to guard and the other compiler lanes.
SCOPE_TMP="$(mktemp -d)" || exit 2
trap 'rm -rf -- "${TMP:?}" "${SCOPE_TMP:?}"' EXIT
scope_rows() { # READER — sets SCOPE_ROWS and SCOPE_RC
  SCOPE_RC=0
  SCOPE_ROWS="$(cd "$ROOT" && "$1" --cli-smoke . 2>"$SCOPE_TMP/err")" || SCOPE_RC=$?
}
scope_matches() { # PATH — whether a scoped row contains this path
  awk -F '\t' -v path="$1" '
    $1 ~ /^cli-(build|include)$/ && (path == $2 || index(path, $2 "/") == 1) { found=1 }
    END { print found ? "true" : "false" }
  ' <<<"$SCOPE_ROWS"
}
scope_table() {
  local path expected
  while IFS='|' read -r path expected; do
    [ "$(scope_matches "$path")" = "$expected" ] && ok "CLI compiled scope: $path" || bad "CLI compiled scope: $path"
  done <<'ROWS'
crates/core/src/lib.rs|true
crates/cli/src/bin/kendex.rs|true
crates/cli/build.rs|true
crates/cli/tests/cli_smoke.rs|true
crates/test_util.rs|true
ui/src/index.css|true
docs/authoring/README.md|false
Cargo.toml|true
Cargo.lock|true
.cargo/config.toml|true
rust-toolchain.toml|true
crates/app/Cargo.toml|true
crates/app/src/editor.rs|false
crates/core/tests/main.rs|false
crates/cli/tests/main.rs|false
README.md|false
ROWS
}
scope_rows "$READS"
[ "$SCOPE_RC" -eq 0 ] || { bad "CLI scope is readable"; cat "$SCOPE_TMP/err"; }
scope_table
grep -qFx $'build\tcrates' <<<"$SCOPE_ROWS" && ok "scoped output retains workspace build rows" || bad "scoped output retains workspace build rows"

# A failed metadata invocation cannot become an empty scoped read set.
mkdir -p "$SCOPE_TMP/bin"
printf '#!/bin/sh\nexit 1\n' >"$SCOPE_TMP/bin/cargo"
chmod +x "$SCOPE_TMP/bin/cargo"
PATH="$SCOPE_TMP/bin:$PATH" scope_rows "$READS"
[ "$SCOPE_RC" -eq 2 ] && grep -qFx 'rust-reads: unreadable=cli-smoke' "$SCOPE_TMP/err" &&
  ok "failed Cargo metadata refuses the scoped read" || bad "failed Cargo metadata refuses the scoped read"

target_rows="$("$READS" --cli-smoke --ci-targets "$ROOT" | tr '\t' ':')" || exit 1
grep -qxF 'package-include:docs/authoring/README.md:kendex-app' <<<"$target_rows" &&
  ok "the embedded guide names its owning app package" || bad "the embedded guide names its owning app package"

integration_reads="$(grep -E '^target:.*:kendex-(cli|core):test:integration$' <<<"$target_rows")" || exit 1
if grep -qxF 'target:skills/orch:kendex-core:test:integration' <<<"$integration_reads" &&
   grep -qxF 'target:.gitignore:kendex-cli:test:integration' <<<"$integration_reads" &&
   grep -qxF 'target:.gitignore:kendex-core:test:integration' <<<"$integration_reads" &&
   ! grep -Eq '^target:\.:' <<<"$integration_reads"; then
  ok "tracked skill readers keep their scoped inputs without reading the whole checkout"
else
  bad "tracked skill readers keep their scoped inputs without reading the whole checkout" \
    "$(grep -E '^target:(\.|\.gitignore|skills/orch):' <<<"$integration_reads")"
fi

# Cargo can enumerate an explicitly declared target after its source goes
# away. The reader must refuse with the missing source and its target.
seed_world crates/demo/src/lib.rs 'fn sample() {}'
printf '[workspace]\nmembers = ["crates/demo"]\nresolver = "2"\n' >"$W/Cargo.toml"
cat >>"$W/crates/demo/Cargo.toml" <<'TOML'

[[test]]
name = "removed"
path = "tests/removed.rs"
TOML
RC=0
OUT="$("$READS" --ci-targets "$W" 2>&1)" || RC=$?
if [ "$RC" -eq 2 ] && [ "$OUT" = 'rust-reads: unreadable=crates/demo/tests/removed.rs package=demo target=test/removed' ]; then
  ok "metadata's missing test source names its owning Cargo target"
else
  bad "metadata's missing test source names its owning Cargo target" "rc=$RC out=$OUT"
fi

printf '\npass: %d   fail: %d\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
