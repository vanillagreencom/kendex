# md-refs parses the verdict protocol:
# V<TAB>source<TAB>line<TAB>rule<TAB>value     a blocking dead reference
# W<TAB>source<TAB>line<TAB>rule<TAB>value     a non-blocking dead reference
# T<TAB>path<TAB>code<TAB>explanation         a skipped target notice
# N<TAB>judged-count                        the reference count
# Rule names are enums; values name the input and target.
# md-refs.awk — what a markdown file cites, what it defines, and whether the
# citations land. Runs over the line stream md-blocks.awk emits in `lines`
# mode, so fenced code, indented code and front matter never reach it. POSIX
# awk, no gawk extensions.
#
#   -v mode=index -v src=PATH
#       H<TAB>src<TAB>slug<TAB>line<TAB>heading text, lower-cased and trimmed
#       I<TAB>src<TAB>id<TAB>line          an explicit <a id="..."> or <a name="...">
#       F<TAB>src                          the file was indexed (it may hold no heading)
#   -v mode=refs -v src=PATH [-v id_prefix=D -v id_width=3]
#       L<TAB>src<TAB>line<TAB>destination<TAB>raw   a link or reference definition
#       C<TAB>src<TAB>line<TAB>path<TAB>kind<TAB>value<TAB>raw   a code-span citation;
#                                        kind is section, anchor, prefix-section
#                                        or content
#       D<TAB>src<TAB>line<TAB>id<TAB>section   a decision ID, with the heading
#                                        the citation names after § or empty
#   -v mode=refs -v grammar=text -v src=PATH [-v id_prefix=D -v id_width=3]
#       the same C and D records out of plain "line<TAB>text" records, for a
#       caller feeding comment text or manifest strings rather than the
#       markdown line stream. Only the `§` forms are read there — a
#       `<path>.md § Heading` citation and a decision ID carrying one:
#       outside markdown a link, a bare path and a bare ID are prose, and a
#       heading with prose after it is the § rule's.
#   -v mode=resolve -v phase=targets|contents|verdict -v tracked=FILE
#         [-v headings=FILE -v contents=FILE -v skips=FILE -v dec_dir=DIR
#          -v dec_judge=0|1 -v dec_index=FILE -v id_prefix=D -v lock_paths=FILE
#          -v unread=FILE]
#       `dec_index` holds the tracked `DECISIONS_DIR/INDEX.md` blob; each
#       of its rows reserves its ID only within that row.
#       `lock_paths` holds newline-separated repo-relative emitted paths from
#       .kendex-lock.json, supplied by gg_md_lock_paths and read in every
#       phase. A citing source at a listed path or below it emits W instead
#       of V. A link or code-span citation from any other source into a
#       listed path or below it is not judged, neither its path nor its
#       heading: the update that renders the target moves it, and the
#       repository's own file names the package at most. An omitted or empty
#       `lock_paths` value judges every reference and keeps it V.
#       Reads the refs records; `targets` prints each tracked markdown path a
#       heading citation needs indexed, `contents` prints
#       target<TAB>phrase for each content citation whose path resolves, and
#       `verdict` prints one V or W record per dead reference as defined above,
#       T<TAB>path<TAB>code<TAB>explanation per `skips` path a
#       judged reference lands on, and a final N<TAB>count of references
#       judged. `unread` lists the targets whose headings the parser could
#       not read, one per line: a heading reference into one is a T record
#       with code `unread`, not a V. The caller answers the `contents` pairs with
#       P<TAB>target<TAB>phrase records for the phrases it found, which
#       `verdict` reads back from `contents`.
#
# Loaded beside md-slug.awk, which holds the text reductions this file calls
# (split_spans, slugify) and reads PRINTABLE, CONTROLS and ESCAPABLE from the
# BEGIN block below.

function rtrim(s) { sub(/[ \t]+$/, "", s); return s }
function ltrim(s) { sub(/^[ \t]+/, "", s); return s }

function emit_heading(text,   base, slug, n) {
  base = slugify(text)
  slug = base
  if (slug in used) {
    n = 1
    slug = base "-" n
    while (slug in used) {
      n++
      slug = base "-" n
    }
  }
  used[slug] = 1
  printf "H\t%s\t%s\t%d\t%s\n", src, slug, line_no, tolower(rtrim(ltrim(text)))
}

function emit_explicit(content,   s, id) {
  s = content
  while (match(s, /<a[ \t]+(id|name)[ \t]*=[ \t]*["'][^"']*["']/)) {
    id = substr(s, RSTART, RLENGTH)
    sub(/^<a[ \t]+(id|name)[ \t]*=[ \t]*["']/, "", id)
    sub(/["']$/, "", id)
    printf "I\t%s\t%s\t%d\n", src, id, line_no
    s = substr(s, RSTART + RLENGTH)
  }
}

# Parse the destination and retain its enclosing link's closing position.
# Angle destinations, escaped punctuation, and optional titles share this read.
function parse_dest(s, p,   c, out, depth, title) {
  LINK_CLOSE = 0
  while (p <= length(s) && substr(s, p, 1) ~ /[ \t]/) p++
  out = ""
  if (substr(s, p, 1) == "<") {
    p++
    while (p <= length(s)) {
      c = substr(s, p, 1)
      if (c == ">") { p++; break }
      if (c == "\\" && index(ESCAPABLE, substr(s, p + 1, 1)) > 0) { out = out substr(s, p + 1, 1); p += 2; continue }
      out = out c
      p++
    }
  } else {
    depth = 0
    while (p <= length(s)) {
      c = substr(s, p, 1)
      if (c == "\\" && index(ESCAPABLE, substr(s, p + 1, 1)) > 0) { out = out substr(s, p + 1, 1); p += 2; continue }
      if (c ~ /[ \t]/) break
      if (c == "(") depth++
      else if (c == ")") { if (depth == 0) break; depth-- }
      out = out c
      p++
    }
  }
  while (p <= length(s) && substr(s, p, 1) ~ /[ \t]/) p++
  title = substr(s, p, 1)
  if (title == "\"" || title == "\047" || title == "(") {
    p++
    depth = 1
    while (p <= length(s) && depth > 0) {
      c = substr(s, p, 1)
      if (c == "\\" && index(ESCAPABLE, substr(s, p + 1, 1)) > 0) { p += 2; continue }
      if (title == "(" && c == "(") depth++
      else if (c == (title == "(" ? ")" : title)) depth--
      p++
    }
    if (depth > 0) return out
    while (p <= length(s) && substr(s, p, 1) ~ /[ \t]/) p++
  }
  if (substr(s, p, 1) == ")") LINK_CLOSE = p
  return out
}

# Relative, no scheme, no leading slash: the references this lane judges.
function is_local(dest) {
  if (dest == "") return 0
  if (dest ~ /^[A-Za-z][A-Za-z0-9+.-]*:/) return 0
  if (dest ~ /^\//) return 0
  return 1
}

# Mask complete inline links, or only those whose destinations are not local.
# Keep positions for section tails. Code spans still carry decision citations,
# so link-shaped text inside them is not masked.
function mask_links(s, external_only,   search, p, start, dest, stop, escapes) {
  split_spans(s)
  search = outside
  p = 1
  while (match(substr(search, p), /\[[^][]*\]\(/)) {
    start = p + RSTART - 1
    # An odd backslash run makes the opening bracket literal text.
    escapes = 0
    while (start > escapes + 1 && substr(search, start - escapes - 1, 1) == "\\") escapes++
    if (escapes % 2) { p = start + RLENGTH; continue }
    dest = parse_dest(search, start + RLENGTH)
    stop = LINK_CLOSE
    if (dest == "" || stop == 0) { p = start + RLENGTH; continue }
    p = stop + 1
    if (!external_only || !is_local(dest))
      s = substr(s, 1, start - 1) sprintf("%*s", stop - start + 1, "") substr(s, stop + 1)
  }
  return s
}

function emit_links(s, original,   i, j, k, dest, raw, tail, path) {
  i = 1
  while (1) {
    j = index(substr(s, i), "](")
    if (j == 0) break
    j = i + j - 1
    dest = parse_dest(s, j + 2)
    k = LINK_CLOSE
    raw = (k > 0) ? substr(s, j, k - j + 1) : substr(s, j)
    if (is_local(dest)) {
      printf "L\t%s\t%d\t%s\t%s\n", src, line_no, dest, raw
      tail = (k > 0) ? substr(original, k + 1) : ""
      path = dest
      sub(/#.*/, "", path)
      if ((path == "" || path ~ /\.md$/) && tail ~ /^[ \t]+§[ \t]+/) {
        sub(/^[ \t]+§[ \t]+/, "", tail)
        printf "C\t%s\t%d\t%s\tprefix-section\t%s\t%s\n", src, line_no, path, tail, dest " § " tail
      }
    }
    i = (k > 0) ? k + 1 : j + 2
  }
  if (s ~ /^[ \t]*\[[^][]+\]:[ \t]*[^ \t]/) {
    j = index(s, "]:")
    dest = parse_dest(s, j + 2)
    if (is_local(dest)) printf "L\t%s\t%d\t%s\t%s\n", src, line_no, dest, rtrim(ltrim(s))
  }
}

# A path alone in a code span is a file being named, not cited: a default
# value, a file a skill writes, a convention. Only the §, :: and # forms point
# a reader at a place in a file, so only they are judged.
function emit_citation(span,   path, rest, i) {
  i = index(span, SECTION_SEP)
  if (i > 0) {
    path = substr(span, 1, i - 1)
    rest = rtrim(substr(span, i + length(SECTION_SEP)))
    if (path ~ /^[A-Za-z0-9._\/-]*\.md$/ && rest != "") printf "C\t%s\t%d\t%s\tsection\t%s\t%s\n", src, line_no, path, rest, span
    return
  }
  i = index(span, "::")
  if (i > 1) {
    path = substr(span, 1, i - 1)
    rest = substr(span, i + 2)
    if (path ~ /^[A-Za-z0-9._\/-]+$/ && index(path, "/") > 0 && rest != "") {
      printf "C\t%s\t%d\t%s\tcontent\t%s\t%s\n", src, line_no, path, rest, span
      return
    }
  }
  i = index(span, "#")
  if (i > 0) {
    path = substr(span, 1, i - 1)
    rest = substr(span, i + 1)
    if (path ~ /^[A-Za-z0-9._\/-]*\.md$/ && rest ~ /^[^ \t]+$/) printf "C\t%s\t%d\t%s\tanchor\t%s\t%s\n", src, line_no, path, rest, span
  }
}

# PREFIX then at least WIDTH digits, bounded by non-alphanumerics. A `§`
# right after the ID cites a section of that decision's file; the heading
# runs to the end of the line, and the prefix rule allows prose after it.
# In plain text only the `§` form is a citation: a bare ID there is prose,
# and the caller's pre-filter is free to open only the files that hold a §.
function emit_ids(s, block_kind,   i, p, q, n, before, after, tail, section) {
  if (id_prefix == "") return
  # HTML block records do not parse Markdown inline links.
  if (grammar != "text" && block_kind != "X") s = mask_links(s, 1)
  p = 1
  while (1) {
    i = index(substr(s, p), id_prefix)
    if (i == 0) return
    i = p + i - 1
    q = i + length(id_prefix)
    n = 0
    while (substr(s, q + n, 1) ~ /^[0-9]$/) n++
    before = (i > 1) ? substr(s, i - 1, 1) : ""
    after = substr(s, q + n, 1)
    if (n >= id_width && before !~ /^[A-Za-z0-9]$/ && after !~ /^[A-Za-z0-9]$/ \
        && !(grammar == "text" && in_url(s, i))) {
      tail = substr(s, q + n)
      section = (index(tail, SECTION_SEP) == 1) ? rtrim(substr(tail, length(SECTION_SEP) + 1)) : ""
      if (grammar != "text" || section != "") \
        printf "D\t%s\t%d\t%s\t%s\n", src, line_no, substr(s, i, q + n - i), section
    }
    p = q + (n > 0 ? n : 1)
  }
}

# Whether the candidate starting at P sits inside a URL: the whitespace
# delimited token it belongs to carries a scheme, or opens protocol-relative.
# is_local() asks this of a markdown destination; outside markdown a link is
# prose wherever in the URL the citation-shaped text falls, so both the path
# citation and the decision ID ask it here rather than each testing the one
# character before itself.
function in_url(s, p,   start, stop, token) {
  start = p
  while (start > 1 && substr(s, start - 1, 1) !~ /[ \t]/) start--
  stop = p
  while (stop <= length(s) && substr(s, stop, 1) !~ /[ \t]/) stop++
  # The WHOLE token, not the part before the candidate: a path walk back
  # crosses the `//` of a scheme, leaving only `https:` behind it.
  token = substr(s, start, stop - start)
  if (index(token, "://") > 0) return 1
  sub(/^[^\/]*/, "", token)
  return substr(token, 1, 2) == "//"
}

# A doc-section citation in plain text: the path token before ` § `, and the
# rest of the line as the heading the prefix rule judges. A token that is not
# a markdown path is prose naming a section and cites nothing.
function emit_text_citation(s,   p, i, j, path, rest) {
  s = mask_links(s, 0)
  p = 1
  while (1) {
    i = index(substr(s, p), SECTION_SEP)
    if (i == 0) return
    i = p + i - 1
    j = i
    while (j > 1 && substr(s, j - 1, 1) ~ /^[A-Za-z0-9._\/-]$/) j--
    path = substr(s, j, i - j)
    rest = rtrim(substr(s, i + length(SECTION_SEP)))
    # A bare `.md` is what the walk back leaves of a placeholder such as
    # `<path>.md`, whose brackets end the token; it names no file.
    if (path ~ /\.md$/ && path != ".md" && path !~ /\/\.md$/ && !in_url(s, j) \
        && rest != "") \
      printf "C\t%s\t%d\t%s\tprefix-section\t%s\t%s\n", src, line_no, path, rest, path SECTION_SEP rest
    p = i + length(SECTION_SEP)
  }
}

# A `..`-walking normalisation; sets ESCAPED when it climbs past the root.
function normalize(p,   n, parts, i, top, stack, out) {
  ESCAPED = 0
  n = split(p, parts, "/")
  top = 0
  for (i = 1; i <= n; i++) {
    if (parts[i] == "" || parts[i] == ".") continue
    if (parts[i] == "..") {
      if (top == 0) { ESCAPED = 1; return "" }
      top--
      continue
    }
    stack[++top] = parts[i]
  }
  out = ""
  for (i = 1; i <= top; i++) out = out (i == 1 ? "" : "/") stack[i]
  return out
}

function dir_of(path,   d) {
  d = path
  if (!sub(/\/[^\/]*$/, "", d)) d = ""
  return d
}

function resolve_from(base_dir, rel) {
  return (base_dir == "") ? normalize(rel) : normalize(base_dir "/" rel)
}

function load_tracked(   line, d, rec, id) {
  while ((getline line < tracked) > 0) {
    tracked_set[line] = 1
    d = line
    while (sub(/\/[^\/]*$/, "", d)) dirs[d] = 1
    if (dec_judge && dec_dir != "" && index(line, dec_dir "/") == 1) {
      d = substr(line, length(dec_dir) + 2)
      if (match(d, /^[^\/]+/)) {
        rec = substr(d, 1, RLENGTH)
        if (index(rec, id_prefix) == 1 && match(substr(rec, length(id_prefix) + 1), /^[0-9]+/)) {
          id = substr(rec, 1, length(id_prefix) + RLENGTH)
          decisions[id] = 1
          # The record itself, when the ID names one markdown file rather
          # than a directory: a § citation reads its headings from there.
          if (rec == d && d ~ /\.md$/ && !(id in decfile)) decfile[id] = line
        }
      }
    }
  }
  close(tracked)
}

# A skip-worktree path can satisfy a reference by its path alone.
function load_sparse(   line, status) {
  if (sparse == "") return
  while ((status = getline line < sparse) > 0) sparse_set[line] = 1
  if (status < 0) {
    printf "md-refs: sparse-read=%s\n", sparse > "/dev/stderr"
    exit 2
  }
  close(sparse)
}

# The INDEX rows. A removed or retired record keeps its row and loses its
# document, per the decider's schemas/decision-format.md. The ID in that
# row reserves the number, but does not authorize citations elsewhere.
# A row opens `| YYYY-` and its second cell is the ID: the
# decider's positional contract, read off the raw blob as the decider reads
# it. A heading citation still needs the decision's document.
function load_dec_index(   line, row, n, cells, id) {
  if (dec_index == "") return
  while ((getline line < dec_index) > 0) {
    row++
    if (line !~ /^\| [0-9][0-9][0-9][0-9]-/) continue
    n = split(line, cells, "|")
    if (n < 3) continue
    id = cells[3]
    sub(/^[ \t]+/, "", id); sub(/[ \t]+$/, "", id)
    if (index(id, id_prefix) != 1 || substr(id, length(id_prefix) + 1) !~ /^[0-9]+$/) continue
    reserved_rows[row SUBSEP id] = 1
  }
  close(dec_index)
}

# The phrases the caller found, keyed target+phrase. A pair absent here is a
# phrase its cited file does not hold.
function load_contents(   line, i, rest, t) {
  if (contents == "") return
  while ((getline line < contents) > 0) {
    if (substr(line, 1, 2) != "P\t") continue
    rest = substr(line, 3)
    i = index(rest, "\t")
    if (i == 0) continue
    t = substr(rest, 1, i - 1)
    found[t SUBSEP substr(rest, i + 1)] = 1
  }
  close(contents)
}

# The paths the source walks skipped, as path<TAB>code<TAB>explanation: the
# code and explanation are this family's text and hold no tab, so the path is
# everything before the last two.
function load_skips(   line) {
  if (skips == "") return
  while ((getline line < skips) > 0)
    if (match(line, /\t[^\t]*\t[^\t]*$/)) skipped[substr(line, 1, RSTART - 1)] = substr(line, RSTART + 1)
  close(skips)
}

function load_headings(   line, f) {
  if (headings == "") return
  while ((getline line < headings) > 0) {
    split(line, f, "\t")
    if (f[1] == "H") { slugs[f[2] "#" f[3]] = 1; texts[f[2] "#" f[5]] = 1 }
    else if (f[1] == "I") slugs[f[2] "#" f[3]] = 1
  }
  close(headings)
}

# A bare section route starts with an existing heading; prose may follow it.
# Exact code-span citations and anchor links keep their exact-match rules.
function has_section_prefix(target, value,   key, prefix, name, tail, number) {
  prefix = target "#"
  value = tolower(value)
  gsub(/[`*_]/, "", value)
  number = ""
  if (match(value, /^[0-9]+(\.[0-9]+)*/) && substr(value, RLENGTH + 1) ~ /^([ \t.,;:!?)]|$)/) number = substr(value, 1, RLENGTH)
  for (key in texts) {
    if (index(key, prefix) != 1) continue
    name = substr(key, length(prefix) + 1)
    gsub(/[`*_]/, "", name)
    if (number != "") {
      if (match(name, /^[0-9]+(\.[0-9]+)*/) && substr(name, 1, RLENGTH) == number && substr(name, RLENGTH + 1) ~ /^[.)]?([ \t]|$)/) return 1
      continue
    }
    if (name == "" || substr(value, 1, length(name)) != name) continue
    tail = substr(value, length(name) + 1)
    if (tail == "" || tail ~ /^[ \t.,;:!?)]/) return 1
  }
  return 0
}

# A path at or below an emitted path; emitted paths are literal, and a
# directory owns what lies below its slash.
function rendered_path(p,   d) {
  d = p
  while (d != "") {
    if (d in rendered) return 1
    if (!sub(/\/[^\/]*$/, "", d)) return 0
  }
  return 0
}

function into_render(t) { return !rendered_path(src_path) && rendered_path(t) }

function fail(rule, value,   kind) {
  if (phase != "verdict") return
  kind = rendered_path(src_path) ? "W" : "V"
  printf "%s\t%s\t%d\t%s\t%s\n", kind, src_path, line_no, rule, value
}

function want_target(t) { if (phase == "targets" && !(t in wanted)) { wanted[t] = 1; print t } }

# A skipped path a judged reference lands on, once, with the reason its walk
# gave: the only per-path notice a passing run keeps.
function seen_target(t) { if (phase == "verdict" && (t in skipped) && !(t in reached)) { reached[t] = 1; printf "T\t%s\t%s\n", t, skipped[t] } }

# A target whose headings the parser could not read: a reference into them is
# unjudged, named once, never dead.
function unread_target(t) {
  if (phase != "verdict" || !(t in unread_set)) return 0
  if (!(t in reached)) { reached[t] = 1; printf "T\t%s\tunread\tthe Markdown parser could not read its headings, so references into them are unjudged\n", t }
  return 1
}

function load_unread(   line) {
  if (unread == "") return
  while ((getline line < unread) > 0) unread_set[line] = 1
  close(unread)
}

function want_content(t, phrase,   key) {
  key = t SUBSEP phrase
  if (phase == "contents" && !(key in asked)) { asked[key] = 1; printf "%s\t%s\n", t, phrase }
}

BEGIN {
  SECTION_SEP = " § "
  for (i = 32; i <= 126; i++) {
    c = sprintf("%c", i)
    PRINTABLE = PRINTABLE c
    if (c !~ /^[A-Za-z0-9]$/ && c != " ") ESCAPABLE = ESCAPABLE c
  }
  for (i = 1; i <= 31; i++) CONTROLS = CONTROLS sprintf("%c", i)
  CONTROLS = CONTROLS sprintf("%c", 127)
  if (mode == "resolve") {
    if (phase != "targets" && phase != "contents" && phase != "verdict") {
      printf "md-refs: phase=%s\n  Expected targets, contents or verdict.\n", phase > "/dev/stderr"
      exit 2
    }
    load_tracked()
    load_sparse()
    if (dec_judge) load_dec_index()
    if (phase == "verdict") { load_headings(); load_contents(); load_skips(); load_unread() }
    if (lock_paths != "") {
      while ((lock_status = getline path < lock_paths) > 0) rendered[path] = 1
      if (lock_status < 0) {
        printf "md-refs: lock-read=%s\n", lock_paths > "/dev/stderr"
        exit 2
      }
      close(lock_paths)
    }
    judged = 0
  } else if (mode == "index") {
    printf "F\t%s\n", src
  } else if (mode != "refs") {
    printf "md-refs: mode=%s\n  Expected index, refs or resolve.\n", mode > "/dev/stderr"
    exit 2
  }
}

mode == "index" {
  split($0, f, "\t")
  line_no = f[2]
  if (f[1] == "H") emit_heading(f[3])
  else emit_explicit(f[3])
  next
}

# Plain text arrives as "line<TAB>text": the text is everything after the
# first tab, because comment text carries tabs of its own.
mode == "refs" && grammar == "text" {
  i = index($0, "\t")
  if (i == 0) next
  line_no = substr($0, 1, i - 1)
  text = substr($0, i + 1)
  emit_text_citation(text)
  emit_ids(text)
  next
}

mode == "refs" {
  split($0, f, "\t")
  line_no = f[2]
  if (f[1] == "H") next
  if (f[1] == "X") {
    emit_ids(f[3], f[1])
    next
  }
  split_spans(f[3])
  for (i = 1; i <= nspans; i++) emit_citation(spans[i])
  emit_links(outside, f[3])
  emit_ids(f[3])
  next
}

mode == "resolve" {
  split($0, f, "\t")
  kind = f[1]
  src_path = f[2]
  line_no = f[3]
  # Only normalize() sets ESCAPED, and a bare `#anchor` never calls it, so
  # the flag is this record's only once it is cleared here.
  ESCAPED = 0
  if (kind == "L") {
    dest = f[4]
    raw = f[5]
    hash = index(dest, "#")
    anchor = ""
    path = dest
    if (hash > 0) { path = substr(dest, 1, hash - 1); anchor = substr(dest, hash + 1) }
    sub(/\/$/, "", path)
    if (path == "") target = src_path
    else target = resolve_from(dir_of(src_path), path)
    if (into_render(target)) next
    judged++
    if (ESCAPED) { fail("link-escape", raw); next }
    if (!(target in tracked_set) && !(target in dirs)) { fail("link-target", raw ":" target); next }
    if (target in sparse_set) next
    seen_target(target)
    if (anchor == "") next
    if (target !~ /\.md$/) { fail("anchor-type", raw ":" target); next }
    want_target(target)
    if (unread_target(target)) next
    if (!((target "#" anchor) in slugs)) fail("anchor-missing", raw ":" target ":" anchor)
    next
  }
  if (kind == "C") {
    path = f[4]
    ckind = f[5]
    value = f[6]
    raw = f[7]
    target = (path == "") ? src_path : resolve_from(dir_of(src_path), path)
    if (ESCAPED || !(target in tracked_set)) {
      relative = target
      target = normalize(path)
      if (ESCAPED || !(target in tracked_set)) {
        # Either spelling of a dead path may be the render's.
        if (into_render(relative) || into_render(target)) next
        judged++
        fail("citation-target", raw ":" path ":" src_path)
        next
      }
    }
    if (into_render(target)) next
    judged++
    if (target in sparse_set) next
    seen_target(target)
    if (ckind == "content") {
      want_content(target, value)
      if (!((target SUBSEP value) in found)) fail("phrase-missing", raw ":" target ":" value)
      next
    }
    want_target(target)
    if (unread_target(target)) next
    if (ckind == "section") {
      if (!((target "#" tolower(value)) in texts)) fail("heading-missing", raw ":" target ":" value)
    } else if (ckind == "prefix-section") {
      if (!has_section_prefix(target, value)) fail("heading-prefix", raw ":" target ":" value)
    } else if (!((target "#" value) in slugs)) fail("anchor-missing", "`" raw "`:" target ":" value)
    next
  }
  if (kind == "D") {
    if (!dec_judge) next
    judged++
    if (src_path == dec_dir "/INDEX.md" && f[5] == "" && ((line_no SUBSEP f[4]) in reserved_rows)) next
    if (!(f[4] in decisions)) { fail("decision-missing", f[4] ":" dec_dir "/" f[4] "-*.md"); next }
    if ((f[4] in decfile) && (decfile[f[4]] in sparse_set)) next
    if (f[4] in decfile) seen_target(decfile[f[4]])
    if (f[5] == "") next
    if (!(f[4] in decfile)) {
      fail("decision-markdown", f[4] SECTION_SEP f[5] ":" dec_dir "/" f[4] "-*.md")
      next
    }
    want_target(decfile[f[4]])
    if (unread_target(decfile[f[4]])) next
    if (!has_section_prefix(decfile[f[4]], f[5])) \
      fail("heading-prefix", f[4] SECTION_SEP f[5] ":" decfile[f[4]] ":" f[5])
    next
  }
}

END {
  if (mode == "resolve" && phase == "verdict") printf "N\t%d\n", judged
}
