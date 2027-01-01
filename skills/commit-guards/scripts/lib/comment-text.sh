# shellcheck shell=bash
# Comment text out of a source file: which grammar a path takes, and the
# scanner that walks a file under it. Sourced by scripts/md-refs; needs
# gg_fail and GG_TMP from lib/common.sh.
#
# The scanner is a character walk with code, string, block-comment and
# heredoc-body states carried across lines. A quoted shell command
# substitution saves its outer string while its shell body is scanned. It
# emits one "line<TAB>text" record per line of comment text and nothing for
# code or a string literal. WANT=strings adds one record per line of every
# string literal's body too, for a caller that judges a manifest's values;
# the walk is the same either way, so there is one extractor. A file that
# ends in any state but code is not extractable: every comment after the
# opener would otherwise be swallowed and the file counted clean. It is not
# a parser: what it does not model is stated in ../../CHECKS.md § comments,
# and the controls in the catalog's tests/comments.test.sh
# (https://github.com/vanillagreencom/kendex/blob/main/skills/commit-guards/tests/comments.test.sh)
# hold each stated limit to its statement.
#
# Bash 3.2-safe, like its parent; the awk inside is POSIX awk — no interval
# expressions, no gensub, no IGNORECASE.

# Every extension the extractor has a grammar for, spelled once here and
# once in the table in ../../CHECKS.md § comments. Two spellings of each name
# because `*` crosses `/` but never stands in for the separator. md-refs
# reads it as its default source path list.
GG_COMMENT_PATHS_DEFAULT="*.rs *.go *.c *.h *.cc *.cpp *.hpp *.java *.kt *.kts *.swift *.wgsl *.js *.mjs *.cjs *.jsx *.ts *.tsx *.css *.scss *.less *.sh *.bash *.zsh *.py *.rb *.toml *.yml *.yaml *.sql *.lua *.html *.htm *.xml *.svg *.vue *.svelte Makefile */Makefile *.mk Dockerfile */Dockerfile"

# The grammar a path takes: its extension first, and for a path with none
# the interpreter its shebang names. Prints nothing for a path this extractor
# has no grammar for. The table this spells is ../../CHECKS.md § comments.
gg_comment_family() { # PATH BLOBFILE — family token on stdout, empty when none
  local path="$1" blob="$2" base ext first
  base="${path##*/}"
  case "$base" in
    Makefile | *.mk | Dockerfile)
      printf 'hash-plain'
      return 0
      ;;
  esac
  case "$base" in
    *.*) ext="${base##*.}" ;;
    *) ext="" ;;
  esac
  case "$ext" in
    rs) printf 'c-rust' ;;
    go) printf 'c-tmpl' ;;
    js | mjs | cjs | jsx | ts | tsx) printf 'c-js' ;;
    c | h | cc | cpp | hpp | java | kt | kts | swift | wgsl | scss | less) printf 'c' ;;
    css) printf 'cblock' ;;
    sh | bash | zsh) printf 'hash-shell' ;;
    py) printf 'hash-py' ;;
    rb) printf 'hash-rb' ;;
    toml) printf 'hash-toml' ;;
    yml | yaml) printf 'hash-plain' ;;
    sql) printf 'sql' ;;
    lua) printf 'lua' ;;
    html | htm | xml | svg | vue | svelte) printf 'xml' ;;
    "")
      # No extension: the shebang decides, and only a shebang does.
      first="$({ head -n 1 -- "$blob" | LC_ALL=C tr -d '\r'; } 2>"$GG_TMP/shebang.err")" \
        || gg_fail_cause shebang-read "$path" "$GG_TMP/shebang.err" "The first line could not be read."
      case "$first" in
        "#!"*) ;;
        *) return 0 ;;
      esac
      case "$first" in
        *sh | *sh[[:space:]]* | *env[[:space:]]*sh*) printf 'hash-shell' ;;
        *python*) printf 'hash-py' ;;
        *ruby*) printf 'hash-rb' ;;
        *node* | *deno* | *bun*) printf 'c-js' ;;
      esac
      ;;
  esac
}

# What a lane prints under its extraction refusal: the reader's own cause,
# `comment-reader:KIND line=N` for a construct left open (a quote, a block
# comment, a heredoc or a quoted substitution),
# `comment-reader:unknown-family:FAM` or `comment-reader:awk-exit status=N`
# otherwise, then which construct it could not follow, so an author edits
# the quote or the opener and not the comment. The first line is pinned in
# the comments and md-refs suites.
gg_comment_error_detail() { # REASON STATUS — sets GG_COMMENT_ERROR_DETAIL
  local reason="$1" kind rest line word
  kind="${reason%%:*}"
  rest="${reason#*:}"
  line="${rest%%:*}"
  word="${rest#*:}"
  case "$kind" in
    unclosed-string) GG_COMMENT_ERROR_DETAIL="comment-reader:$kind line=$line
The comment reader found no close for the quote it read as opening on line $line,
so it cannot tell comment text from string text after it. Either the file
leaves that string open, or the quoting is a shape the reader does not model:
CHECKS.md § comments lists both." ;;
    unclosed-block) GG_COMMENT_ERROR_DETAIL="comment-reader:$kind line=$line
The block comment opened on line $line never closes." ;;
    unclosed-heredoc) GG_COMMENT_ERROR_DETAIL="comment-reader:$kind line=$line
The heredoc opened on line $line never reaches its terminator line: $word" ;;
    unclosed-substitution) GG_COMMENT_ERROR_DETAIL="comment-reader:$kind line=$line
The quoted command substitution opened on line $line never closes." ;;
    unknown-family) GG_COMMENT_ERROR_DETAIL="comment-reader:$reason
The comment reader has no grammar for this family." ;;
    *) GG_COMMENT_ERROR_DETAIL="comment-reader:awk-exit status=$2
The comment reader exited with status $2.${reason:+ $reason}" ;;
  esac
}

# md-refs, the one consumer, parses stdout as line<TAB>text. An extraction refusal
# uses stderr enum:line[:terminator], retained in GG_COMMENT_ERROR.
# The comment text of one file under one grammar, as "line<TAB>text"
# records. A block comment spanning lines emits one record per line. A
# shebang on line 1 of a hash-family file is not a comment. PATH is the
# name a diagnostic gives the file; FILE is the blob it reads. WANT
# `strings` adds each string literal's body to the records, per line as a
# block comment is; anything else, including nothing, keeps to comments.
gg_comment_text() { # FAMILY FILE PATH [WANT] — records on stdout
  local fam="$1" file="$2" path="$3" want="${4:-comments}" status=0 reason want_str=0
  [ "$want" != strings ] || want_str=1
  GG_COMMENT_ERROR=""
  GG_COMMENT_ERROR_DETAIL=""
  local base=c rust=0 tmpl=0 js=0 shell=0 esc_single=1 triple=0 str_multi=0
  case "$fam" in
    c) ;;
    # A Rust string literal spans lines, with or without a trailing
    # backslash; a C or JavaScript one ends at the line.
    c-rust) rust=1 str_multi=1 ;;
    c-tmpl) tmpl=1 ;;
    c-js) tmpl=1 js=1 ;;
    cblock) base=cblock ;;
    hash-shell) base=hash shell=1 esc_single=0 str_multi=1 ;;
    hash-py) base=hash triple=1 ;;
    hash-rb) base=hash ;;
    hash-toml) base=hash esc_single=0 triple=1 ;;
    hash-plain) base=hash esc_single=0 ;;
    sql | lua | xml) base="$fam" ;;
    *) gg_fail comment-family "$fam" "The comment extractor received an unknown language family." ;;
  esac
  # The apostrophe arrives as a variable: the program is a single-quoted
  # literal, and not every awk reads a hex escape.
  LC_ALL=C awk -v fam="$base" -v rust="$rust" -v tmpl="$tmpl" -v js="$js" -v shell="$shell" \
    -v esc_single="$esc_single" -v triple="$triple" -v str_multi="$str_multi" \
    -v want_str="$want_str" -v sq="'" '
  function word(ch) { return ch ~ /[A-Za-z0-9_]/ }
  function js_opens_operand(token) {
    return token == "" || token ~ /^[([{;,=:?~!%^&|*+-]$/ ||
      token ~ /^(=>|!==?|return|throw|case|delete|void|typeof|new|in|instanceof|yield|await|else|do|default)$/
  }
  # Whether S ends inside an arithmetic `((`: more openers than closers.
  function in_arith(s,   n, k) {
    n = 0
    while ((k = index(s, "((")) > 0) { n++; s = substr(s, k + 2) }
    return n > gsub(/\)\)/, "", s)
  }
  BEGIN {
    st = "code"; d = ""; e = 0; m = 0; pend = ""; hdw = ""; hds = 0; opened = 0; subn = 0; sbeg = 1
    if (fam == "c") { bo = "/*"; bc = "*/"; lead = "//"; cls = "[\"" sq "/" (tmpl ? "`" : "") "]" }
    else if (fam == "cblock") { bo = "/*"; bc = "*/"; lead = ""; cls = "[\"" sq "/]" }
    else if (fam == "hash") { bo = ""; bc = ""; lead = "#"; cls = "[\"" sq "#" (shell ? "<()\\\\" : "") "]" }
    else if (fam == "sql") { bo = "/*"; bc = "*/"; lead = "--"; cls = "[\"" sq "/-]" }
    else if (fam == "lua") { bo = "--[["; bc = "]]"; lead = "--"; cls = "[\"" sq "-]" }
    else if (fam == "xml") { bo = "<!--"; bc = "-->"; lead = ""; cls = "[<]" }
    else { print "unknown-family:" fam > "/dev/stderr"; st = "bad"; exit 3 }
  }
  {
    line = $0; n = length(line); i = 1
    if (NR == 1 && fam == "hash" && substr(line, 1, 2) == "#!") next
    if (st == "heredoc") {
      probe = line
      if (hds) sub(/^\t+/, "", probe)
      if (probe == hdw) st = "code"
      next
    }
    if (st == "block") {
      j = index(line, bc)
      if (j == 0) { print NR "\t" line; next }
      print NR "\t" substr(line, 1, j - 1)
      i = j + length(bc); st = "code"
    }
    while (i <= n) {
      if (st == "str") {
        # Inside a literal only its closer and an escape matter.
        rest = substr(line, i)
        if (!match(rest, scls)) { i = n + 1; break }
        i += RSTART - 1
        c = substr(line, i, 1)
        # Double quotes around $(...) remain open while the substitution is
        # scanned for the shell shapes this extractor tracks. Save the outer
        # literal so quotes and heredocs in that code cannot replace it.
        if (shell && d == "\"" && c == "$" && substr(line, i, 2) == "$(") {
          subn++
          subdepth[subn] = 1; subd[subn] = d; sube[subn] = e; subm[subn] = m
          subopened[subn] = opened; subscls[subn] = scls; substart[subn] = NR
          subsbeg[subn] = sbeg
          st = "code"; i += 2; continue
        }
        if (c == "$") { i++; continue }
        if (e && c == "\\") { i += 2; continue }
        if (substr(line, i, length(d)) == d) {
          if (want_str) print NR "\t" substr(line, sbeg, i - sbeg)
          st = "code"; i += length(d); continue
        }
        i++; continue
      }
      rest = substr(line, i)
      if (js) {
        if (match(rest, /^[[:space:]]+/)) { i += RLENGTH; continue }
      } else {
        if (!match(rest, cls)) break
        i += RSTART - 1
      }
      c = substr(line, i, 1)
      if (bo != "" && substr(line, i, length(bo)) == bo) {
        j = index(substr(line, i + length(bo)), bc)
        if (j == 0) { print NR "\t" substr(line, i + length(bo)); st = "block"; opened = NR; i = n + 1; break }
        print NR "\t" substr(line, i + length(bo), j - 1)
        i += length(bo) + j - 1 + length(bc); continue
      }
      if (lead != "" && substr(line, i, length(lead)) == lead) {
        # A hash opens a comment only at the start of a word: `$#` and
        # `${x#y}` are not comments, and neither is a fragment glued to a
        # URL or a key.
        if (fam == "hash" && i > 1 && substr(line, i - 1, 1) !~ /[ \t]/) { i++; continue }
        t = substr(line, i + length(lead))
        if (fam == "c") sub(/^[\/!]/, "", t)
        print NR "\t" t
        i = n + 1; break
      }
      # Use the previous significant token, not the line prefix: an operand
      # can start on the next line, even after intervening comments.
      if (js && c == "/" && js_opens_operand(prev)) {
        in_class = 0
        for (j = i + 1; j <= n; j++) {
          rc = substr(line, j, 1)
          if (rc == "\\") { j++; continue }
          if (rc == "[") in_class = 1
          else if (rc == "]") in_class = 0
          else if (rc == "/" && !in_class) break
        }
        # A comment leader is stronger evidence than an ambiguous regex closer.
        if (j <= n && substr(line, j, 2) !~ /^\/[\/*]$/) {
          prev = "operand"; i = j + 1; continue
        }
      }
      if (js) {
        if (match(rest, /^(=>|!==?|>+=?)/)) {
          prev = substr(rest, 1, RLENGTH); i += RLENGTH; continue
        }
        if (match(rest, /^[[:alnum:]_$#\200-\377]+|^\+\+|^--/)) {
          # A keyword-shaped property after a dot still ends an operand.
          prev = (prev == ".") ? "operand" : substr(rest, 1, RLENGTH)
          i += RLENGTH; continue
        }
        prev = (c == "\"" || c == sq || c == "`" || (c == "!" && !js_opens_operand(prev))) ? "operand" : c
      }
      if (shell && subn > 0 && c == "(") { subdepth[subn]++; i++; continue }
      # Outside a string a shell backslash quotes the next character, so an
      # escaped quote between two closed strings, or in a case pattern or a
      # `[[ =~ ]]` regex, opens nothing.
      if (shell && c == "\\") { i += 2; continue }
      if (shell && subn > 0 && c == ")") {
        subdepth[subn]--
        if (subdepth[subn] == 0) {
          st = "str"; d = subd[subn]; e = sube[subn]; m = subm[subn]
          opened = subopened[subn]; scls = subscls[subn]
          # The substitution is part of the literal, so its body resumes where
          # the literal began, not after the `)`.
          sbeg = (subsbeg[subn] > 0) ? subsbeg[subn] : 1
          delete subdepth[subn]; delete subd[subn]; delete sube[subn]; delete subm[subn]
          delete subopened[subn]; delete subscls[subn]; delete substart[subn]
          delete subsbeg[subn]
          subn--
        }
        i++; continue
      }
      if (c == "<") {
        # A shell heredoc: its body starts on the next line and is neither
        # code nor comment until the terminator line. `<<<` is a here-string
        # and `<<` inside `((...))` is a shift. The word is any run up to a
        # blank or an operator character, its quotes stripped, so the
        # terminator line is matched whole (`END-OF`, not `END`).
        if (shell && substr(line, i, 3) == "<<<") { i += 3; continue }
        if (shell && substr(line, i, 2) == "<<" && !in_arith(substr(line, 1, i - 1))) {
          rest = substr(line, i + 2); hdflag = 0
          if (substr(rest, 1, 1) == "-") { hdflag = 1; rest = substr(rest, 2) }
          sub(/^[ \t]*/, "", rest)
          q = substr(rest, 1, 1)
          if (q == "\\") { rest = substr(rest, 2); q = "" }
          if (q == sq || q == "\"") {
            rest = substr(rest, 2)
            j = index(rest, q)
            w = (j > 0) ? substr(rest, 1, j - 1) : rest
          } else {
            match(rest, /^[^ \t&;|<>]*/)
            w = substr(rest, 1, RLENGTH)
          }
          if (pend == "" && w != "") { pend = w; hds = hdflag }
          i += 2; continue
        }
        i++; continue
      }
      # Anything else the class lists is a leader that did not complete
      # (a lone slash or dash) and opens nothing.
      if (c != "\"" && c != sq && c != "`") { i++; continue }
      if (c == sq && rust) {
        # A char literal is one char (or one escape) between quotes; any
        # other quote is a lifetime or a label and opens nothing.
        if (substr(line, i, 2) == sq "\\") {
          j = index(substr(line, i + 3), sq)
          i = (j == 0) ? n + 1 : i + 3 + j
          continue
        }
        if (substr(line, i + 2, 1) == sq) { i += 3; continue }
        i++; continue
      }
      d = c; e = 1; m = (c == "`") ? 1 : str_multi
      if (rust && c == "\"") {
        # r"..." and r#"..."# close only on the quote followed by as many
        # hashes as opened it, with no escapes inside.
        k = i - 1; h = 0
        while (k >= 1 && substr(line, k, 1) == "#") { k--; h++ }
        if (k >= 1 && substr(line, k, 1) == "r" \
            && (k == 1 || !word(substr(line, k - 1, 1)) \
                || (substr(line, k - 1, 1) == "b" && (k == 2 || !word(substr(line, k - 2, 1)))))) {
          d = "\""; while (h-- > 0) d = d "#"
          e = 0; m = 1
        }
      }
      if (triple && substr(line, i, 3) == c c c) { d = c c c; m = 1 }
      if (fam == "hash" && c == sq) {
        if (!esc_single) e = 0
        if (shell && i > 1 && substr(line, i - 1, 1) == "$") e = 1
      }
      scls = "[" c "\\\\" ((shell && c == "\"") ? "$" : "") "]"
      st = "str"; opened = NR; i += length(d); sbeg = i
    }
    # A literal still open at the line end contributes the rest of the line,
    # and the next line contributes from its start, as a block comment does.
    if (want_str && st == "str") { print NR "\t" substr(line, sbeg); sbeg = 1 }
    if (pend != "") { st = "heredoc"; hdw = pend; pend = ""; opened = NR }
    else if (st == "str" && !m) st = "code"
  }
  END {
    if (st == "bad") exit 3
    if (st == "code" && subn == 0) exit 0
    if (st == "block") what = "unclosed-block"
    else if (st == "heredoc") what = "unclosed-heredoc"
    else if (st == "code" && subn > 0) { what = "unclosed-substitution"; opened = substart[subn] }
    else what = "unclosed-string"
    print what ":" opened ((st == "heredoc") ? ":" hdw : "") > "/dev/stderr"
    exit 3
  }
  ' "$file" 2>"$GG_TMP/extract.err" || status=$?
  if [ "$status" -ne 0 ]; then
    # not-a-path: the extractor diagnostic is text, not a file name.
    reason="$(cat -- "$GG_TMP/extract.err")" \
      || gg_fail diagnostic-read "$GG_TMP/extract.err" "Could not read extractor diagnostics."
    case "$reason" in
      unclosed-* | unknown-family:*) GG_COMMENT_ERROR="$reason" ;;
      *) GG_COMMENT_ERROR="awk-exit:$status" ;;
    esac
    gg_comment_error_detail "$reason" "$status"
    return "$status"
  fi
}
