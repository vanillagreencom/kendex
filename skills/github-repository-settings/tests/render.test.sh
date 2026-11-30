#!/usr/bin/env bash
# The canonical valid render, asserted green, plus the properties a caller
# relies on: reproducibility, the AGENTS.md splice, adopt, and the lock.
#
# § Controls: without one canonical render asserted green, a validator that
# rejects everything satisfies the entire red set.

. "$(dirname "$0")/lib/harness.sh"

repo="$(bi_new_repo canonical)"

# `adopt` takes the hand-written region over AND reports it: the managed
# region is one directive line, so anything longer is a finding here. The
# marker it just wrote is what makes the repair a single `render`.
expect_red agents-region "a fresh repo's hand-written region is adopted and reported" \
  adopt --repo "$repo"
if bi_carries 'adopted AGENTS.md § Code Review Rules'; then
  ok 'and the adoption report survives the findings record'
else
  bad 'and the adoption report survives the findings record' "$bi_out"
fi
# And reaches a merged stream first. The report is stdout, which block-buffers
# through a pipe and would otherwise flush at exit, after the unbuffered
# stderr record; `bi_run` captures with `2>&1`, which is how every automated
# reader of this verb sees it.
if python3 - "$bi_out" <<'ORDER'; then
import sys
lines = sys.argv[1].split("\n")
report = [i for i, ln in enumerate(lines) if ln.startswith("adopted AGENTS.md")]
record = [i for i, ln in enumerate(lines) if ln.startswith("bot-instructions: findings=")]
if not report or not record:
    sys.exit(f"the capture holds report={report} record={record}; both are required")
if report[0] > record[0]:
    sys.exit(f"the report printed after the findings record: {report[0]} > {record[0]}")
ORDER
  ok 'and prints before it in a merged capture'
else
  bad 'and prints before it in a merged capture' "$bi_out"
fi
# The bootstrap's own starting state: `references/checklist.md` step 6 adds a
# bare heading by hand and step 8 adopts it. There is nothing under it for
# `render` to migrate, so adopt takes the region over and reports nothing.
bare="$(bi_new_repo bare-heading)"
printf '# fixture\n\nx\n\n## Code Review Rules\n\n## Something else\n\nText.\n' \
  > "$bare/AGENTS.md"
git -C "$bare" add -A >/dev/null 2>&1
expect_green "a bare heading adopts with no finding" adopt --repo "$bare"
expect_green "and renders the directive into it" render --repo "$bare"

expect_green "the canonical TOML renders" render --repo "$repo"
expect_green "and checks clean" check --repo "$repo"
expect_green "a second adopt over the rendered region reports nothing" adopt --repo "$repo"

appended="$(bi_new_repo nested-append)" || exit 1
cat >>"$appended/kendex.toml" <<'TOML'

[bot-instructions.doctrine.append]
declined = """
First repository rule.

Second repository rule.
"""
TOML
bi_must_adopt --repo "$appended" || exit 1
bi_must render --repo "$appended" || exit 1
if python3 -B - "$BI_ROOT/skills/github-repository-settings" "$appended" <<'PY'; then
from pathlib import Path
import sys
sys.path.insert(0, sys.argv[1] + "/scripts")
from lib import spec, tree
doctrine = spec.load(tree.Worktree(sys.argv[1]), "SKILL.md", "schemas/renders.md")
text = (Path(sys.argv[2]) / ".github/instructions/code-review.md").read_text()
section = text.split("\n## declined\n", 1)[1].split("\n## ", 1)[0]
paragraphs = [p.strip() for p in section.strip().split("\n\n") if p.strip()]
assert paragraphs[-2:] == ["First repository rule.", "Second repository rule."], paragraphs
assert paragraphs[0] == doctrine.blocks["declined"].strip().split("\n\n")[0], paragraphs[0]
PY
  ok "a two-paragraph append keeps its paragraphs under its block in the pointed file"
else
  bad "a two-paragraph append keeps its paragraphs under its block in the pointed file"
fi

# Reproducible from its inputs: no timestamps and no input hashes, so an
# unrelated re-render is not a diff.
before="$(cat "$repo/.coderabbit.yaml" "$repo/.pr_agent.toml" "$repo/AGENTS.md")"
if bi_must render --repo "$repo"; then
  after="$(cat "$repo/.coderabbit.yaml" "$repo/.pr_agent.toml" "$repo/AGENTS.md")"
  [ "$before" = "$after" ] && ok "a second render writes the same bytes" \
    || bad "a second render writes the same bytes"
fi

for path in .coderabbit.yaml .pr_agent.toml best_practices.md REVIEW.md \
            .github/copilot-instructions.md .github/instructions/tests.instructions.md \
            .github/instructions/code-review.md \
            .macroscope/ignore.md .macroscope/correctness/doctrine.md \
            .macroscope/correctness/tests.md; do
  [ -f "$repo/$path" ] && ok "wrote $path" || bad "wrote $path"
done

# The package's default surfaces reach every route a repo surface reaches,
# though the canonical TOML declares none of them. The expected set is read
# off the spec copy, floored at one and required to hold `docs-architecture`, so an
# emptied section fails as a broken fixture rather than passing as no work.
if python3 -B - "$BI_ROOT/skills/github-repository-settings" "$repo" <<'PY'; then
from pathlib import Path
import sys
sys.path.insert(0, sys.argv[1] + "/scripts")
from lib import spec, tree
defaults = spec.load(tree.Worktree(sys.argv[1]), "SKILL.md", "schemas/renders.md").surfaces
names = [d["name"] for d in defaults]
assert "docs-architecture" in names, f"the spec copy's default surfaces lost docs-architecture: {names}"
repo = Path(sys.argv[2])
for d in defaults:
    copilot = (repo / f".github/instructions/{d['name']}.instructions.md").read_text()
    assert f'applyTo: "{",".join(d["globs"])}"' in copilot.split("---")[1], copilot
    assert d["instructions"].strip().split("\n")[0] in copilot, copilot
    assert (repo / f".macroscope/correctness/{d['name']}.md").is_file(), d["name"]
    assert f"\n## {d['name']}\n" in (repo / "best_practices.md").read_text(), d["name"]
    assert d["globs"][0] in (repo / ".coderabbit.yaml").read_text(), d["name"]
PY
  ok "every default surface renders on every surface route with no manifest entry"
else
  bad "every default surface renders on every surface route with no manifest entry"
fi

# The consumer's architecture entry supplies the scope and rules for all
# four bots that read surfaces.
override="$(bi_new_repo default-surface-override)" || exit 1
bi_must_adopt --repo "$override" || exit 1
cat >>"$override/kendex.toml" <<'TOML' || exit 1

[[bot-instructions.surface]]
name = "docs-architecture"
globs = ["docs/architecture/*.md"]
instructions = """
A repo's own plan rules.
"""
TOML
if bi_must render --repo "$override"; then
  if python3 -B - "$BI_ROOT/skills/github-repository-settings" "$override" <<'PY'; then
from pathlib import Path
import sys

sys.path.insert(0, sys.argv[1] + "/scripts")
from lib import spec, tree

defaults = spec.load(tree.Worktree(sys.argv[1]), "SKILL.md", "schemas/renders.md").surfaces
default = next(surface for surface in defaults if surface["name"] == "docs-architecture")
default_line = default["instructions"].strip().splitlines()[0]
repo = Path(sys.argv[2])
destinations = {
    ".github/instructions/docs-architecture.instructions.md": 'applyTo: "docs/architecture/*.md"',
    ".macroscope/correctness/docs-architecture.md": '  - "docs/architecture/*.md"',
    ".coderabbit.yaml": "docs/architecture/*.md",
    "best_practices.md": "Applies to docs/architecture/*.md.",
}
for path, scope in destinations.items():
    text = (repo / path).read_text()
    assert scope in text, path
    assert text.count("A repo's own plan rules.") == 1, path
    assert "docs/architecture/**" not in text, path
    assert default_line not in text, f"{path}: default instructions leaked"
PY
    ok "the consumer's architecture surface replaces the default on every surface route"
  else
    bad "the consumer's architecture surface replaces the default on every surface route"
  fi
fi

# A repo declaring no surface of its own still carries the default ones, so
# the renders that turn on having any surface see them: Copilot's Path rules
# pointer, and the largest surfaces a Qodo budget finding names.
bare_surfaces="$(bi_new_repo no-repo-surface)" || exit 1
python3 - "$bare_surfaces/kendex.toml" <<'PY' || bad "the no-surface fixture drops the repo surfaces"
import sys
path = sys.argv[1]
s = open(path).read()
cut = s.index("\n[[bot-instructions.surface]]")
open(path, "w").write(s[:cut + 1])
PY
if bi_must_adopt --repo "$bare_surfaces" && bi_must render --repo "$bare_surfaces"; then
  if grep -q '^## Path rules$' "$bare_surfaces/.github/copilot-instructions.md"; then
    ok "copilot-instructions.md points at the path rules with only default surfaces"
  else
    bad "copilot-instructions.md points at the path rules with only default surfaces"
  fi
  printf '\n[bot-instructions.budgets]\nqodo_best_practices_lines = 1\n' >>"$bare_surfaces/kendex.toml"
  expect_clause qodo-best-practices "Largest surfaces — docs-architecture: 1" \
    "a Qodo budget finding names the default surfaces when the repo declares none" \
    render --dry-run --repo "$bare_surfaces"
fi

# One title. A consumer that lints every tracked markdown file rejects a
# second level-one heading, and Copilot reads the levels below all the same.
for f in .github/copilot-instructions.md .github/instructions/code-review.md; do
  if [ "$(grep -c '^# ' "$repo/$f")" -eq 1 ]; then
    ok "$f carries one level-one heading"
  else
    bad "$f carries one level-one heading" \
        "$(grep '^#' "$repo/$f" | head -4 | tr '\n' ' ')"
  fi
done

# Copilot is sent to the pointed file rather than handed a second copy of the
# doctrine, and the pointer is one unwrapped line carrying the path. Which
# blocks the file restates under it is `doctrine-routing.test.sh`'s rows.
if grep -q '^## Code review$' "$repo/.github/copilot-instructions.md" \
   && grep -q '^The complete review doctrine .*`\.github/instructions/code-review\.md`\.' \
        "$repo/.github/copilot-instructions.md"; then
  ok 'copilot-instructions.md points at the pointed file'
else
  bad 'copilot-instructions.md points at the pointed file' \
      "$(grep '^#\|code-review' "$repo/.github/copilot-instructions.md" | head -4 | tr '\n' ' ')"
fi

# CodeRabbit reaches the doctrine by reference: the patterns name the file and
# CodeRabbit loads it, so `.coderabbit.yaml` restates one block and no more.
if grep -A5 '^ *filePatterns:$' "$repo/.coderabbit.yaml" \
     | grep -q '^ *\.github/instructions/code-review\.md$'; then
  ok 'code_guidelines.filePatterns names the pointed file'
else
  bad 'code_guidelines.filePatterns names the pointed file' \
      "$(grep -A3 filePatterns "$repo/.coderabbit.yaml" | tr '\n' ' ')"
fi

# `.macroscope/ignore.md` is markdown by extension only. Macroscope documents
# it as one glob per line with `#` comments and blank lines ignored
# (../references/limits.md § Macroscope cites the page), so an HTML comment there
# is a pattern matching nothing, the marker included.
if grep -qF '<!--' "$repo/.macroscope/ignore.md"; then
  bad 'ignore.md carries no HTML comment' \
      "$(grep -F '<!--' "$repo/.macroscope/ignore.md" | tr '\n' ' ')"
else
  ok 'ignore.md carries no HTML comment'
fi
if head -1 "$repo/.macroscope/ignore.md" | grep -q '^# generated by bot-instructions'; then
  ok "ignore.md's marker line opens with #"
else
  bad "ignore.md's marker line opens with #" "$(head -1 "$repo/.macroscope/ignore.md")"
fi
# Every line that is neither blank nor a comment is one glob: no whitespace
# inside it, so a reason or a stray prose line would show here as a pattern.
if grep -v '^#' "$repo/.macroscope/ignore.md" | grep -v '^$' | grep -q '[[:space:]]'; then
  bad 'every non-comment line of ignore.md is a single glob' \
      "$(grep -v '^#' "$repo/.macroscope/ignore.md" | grep -v '^$' | grep '[[:space:]]' | tr '\n' ' ')"
else
  ok 'every non-comment line of ignore.md is a single glob'
fi

# The generator owns exactly the slice from the heading to the next heading at
# that level or above, and never the rest.
grep -q '^# fixture$' "$repo/AGENTS.md" && ok "the splice leaves the repo's own heading" \
  || bad "the splice leaves the repo's own heading"
grep -q '^## Something else$' "$repo/AGENTS.md" && ok "the splice leaves the following section" \
  || bad "the splice leaves the following section"
pointed="$repo/.github/instructions/code-review.md"
grep -q 'Tracked: <FIX-n>' "$pointed" && ok "[bot-instructions.repo] tracker substitutes into reply-contract" \
  || bad "[bot-instructions.repo] tracker substitutes into reply-contract"
grep -q '\.claude/agents/\*\*' "$pointed" \
  && ok "the exclusion set rides render-out-of-scope into the pointed file" \
  || bad "the exclusion set rides render-out-of-scope into the pointed file"
grep -q '\.claude/settings\.json' "$pointed" \
  && bad "a merged harness file was derived as an exclusion" \
  || ok "a harness root's own files are not derived: the repo owns .claude/settings.json"

# The owned region is the marker and the directive, and no doctrine at all.
if python3 - "$repo" <<'REGION'; then
import sys
lines = open(sys.argv[1] + "/AGENTS.md").read().split("\n")
at = lines.index("## Code Review Rules")
end = next(i for i in range(at + 1, len(lines)) if lines[i].startswith("## "))
body = [ln for ln in lines[at + 1:end] if ln.strip()]
want = ["If you are a review agent reviewing code, "
        "read .github/instructions/code-review.md before you comment."]
if len(body) != 2 or not body[0].startswith("<!-- generated by bot-instructions "):
    sys.exit(f"the region is not a marker and one line: {body}")
if body[1:] != want:
    sys.exit(f"the directive line is {body[1:]}, wanted {want}")
REGION
  ok "the owned region is the marker and one directive line"
else
  bad "the owned region is the marker and one directive line"
fi

# `--staged` judges one coherent state: a worktree input that moved on does
# not decide what the staged outputs are compared against.
git -C "$repo" add -A >/dev/null 2>&1
printf '\n[[bot-instructions.exclusions.path]]\nglob = "docs/**"\nreason = "prose"\n' >> "$repo/kendex.toml"
expect_green "--staged ignores a worktree TOML the index does not carry" check --staged --repo "$repo"
expect_red drift "the worktree check reds on the same state" check --repo "$repo"
git -C "$repo" checkout -- kendex.toml

# kendex installs a skill by symlinking `.agents/skills/<name>` at its source,
# so the documented `--spec` value is a symlink to a directory. The two roots
# an operator names are resolved once at startup.
link="$BI_TMP/spec-link"
rm -f "$link"
ln -s "$BI_ROOT/skills/github-repository-settings" "$link"
expect_green "--spec through a symlink to the package resolves" \
  check --repo "$repo" --spec "$link"
repo_link="$BI_TMP/repo-link"
rm -f "$repo_link"
ln -s "$repo" "$repo_link"
expect_green "--repo through a symlink to the repository resolves" check --repo "$repo_link"

# The AGENTS.md splice is a read-modify-write, and it splices the bytes the
# write phase itself read. An edit landing immediately BEFORE that read is in
# those bytes, so the run must carry it through — a splice fed from a
# separate read made before the edit computes its output from that stale copy
# and drops the edit, reporting success. Run in-process against the real verb,
# because a shell cannot land a write inside another process's write phase on
# demand.
window="$(bi_rendered_repo write-window)" || exit 1
if python3 - "$BI_ROOT/skills/github-repository-settings" "$window" <<'PROBE'; then
import os, sys
PKG, repo = sys.argv[1], sys.argv[2]
sys.path.insert(0, os.path.join(PKG, "scripts"))
from lib import fsutil, run, verbs, tree

EDIT = "\nan editor landed here\n"
agents = os.path.join(repo, "AGENTS.md")

def ctx():
    return run.Context(repo, tree.Worktree(repo), tree.Worktree(PKG),
                       ("SKILL.md", "schemas/renders.md"), "render",
                       ("SKILL.md", "schemas/renders.md"),
                       os.path.join(PKG, "scripts", "bot-instructions"))

def edit():
    with open(agents, "a") as fh:
        fh.write(EDIT)

def render_with(hook):
    original = fsutil.read_text
    fsutil.read_text = lambda *a, **kw: hook(original, *a, **kw)
    try:
        verbs.render_verb(ctx(), repo)
        return None
    except Exception as exc:
        return str(exc)
    finally:
        fsutil.read_text = original

once = []
def before_read(original, root, rel):
    if rel == "AGENTS.md" and not once:
        once.append(True)
        edit()
    return original(root, rel)

failed = render_with(before_read)
if not once:
    sys.exit("the write phase never read AGENTS.md, so this probe proved nothing")
if failed is not None:
    sys.exit(f"the render refused an edit its own read carried: {failed}")
if EDIT not in open(agents).read():
    sys.exit("the render reported success and dropped an edit it had read")

# The control: nothing injected, so the render must still write.
if render_with(lambda o, *a: o(*a)) is not None:
    sys.exit("the control render failed")
PROBE
  ok "the splice carries an edit the write phase itself read"
else
  bad "the splice carries an edit the write phase itself read"
fi

# The every-flag-false return, and a dry run, both write nothing and say so.
nothing="$(bi_minimal_repo nothing-enabled)"
printf '%s' "$BI_MIN_HEAD" > "$nothing/kendex.toml"
expect_green 'a render with every [bot-instructions.bots] flag false writes nothing' render --repo "$nothing"

dry="$(bi_new_repo dry-run-preview)"
bi_must_adopt --repo "$dry" || exit 1
bi_commit "$dry"
expect_green 'a dry run validates and previews the set' render --dry-run --repo "$dry"
if git -C "$dry" status --porcelain | grep -q .; then
  bad 'and writes nothing' "$(git -C "$dry" status --porcelain | tr '\n' ' ')"
else
  ok 'and writes nothing'
fi

# `renders.md` § Common rules: repo text is never reflowed, `tone_instructions`
# alone excepted. `[bot-instructions.repo] summary` reaches three surfaces, and the doctrine
# paragraph-joiner would put a two-line summary on one line at two of them
# while `.pr_agent.toml` carried it unreflowed.
if python3 - "$repo" <<'SUMMARY'; then
import sys
repo = sys.argv[1]
want = ("fixture is a small repository the bot-instructions suites render end to end. It\n"
        "has one skill render tree, one harness render tree, and one test directory.")
assert "\n" in want, "the fixture summary is no longer multi-line"
missing = [rel for rel in (".github/copilot-instructions.md",
                           ".macroscope/correctness/doctrine.md",
                           ".pr_agent.toml")
           if want not in open(repo + "/" + rel).read()]
if missing:
    sys.exit("reflowed in: " + ", ".join(missing))
SUMMARY
  ok 'a multi-line [bot-instructions.repo] summary keeps its line breaks on every surface'
else
  bad 'a multi-line [bot-instructions.repo] summary keeps its line breaks on every surface'
fi

# `exclude_globs` renders as prose on the three surfaces with no exclude field
# of their own, one blank line under the instructions. Appended with a space
# it joins the closing fence of a fenced `instructions`, which then closes
# nothing, and the sentence and everything after it render as code.
fenced="$(bi_new_repo fenced-surface)"
{
  cat "$BI_FIXTURES/canonical.toml"
  cat <<'SURFACE'

[[bot-instructions.surface]]
name = "fenced"
globs = ["src/**"]
exclude_globs = ["src/tests/**"]
instructions = """
Run the example before reporting a defect against it.

```
kendex render --dry-run
```
"""
SURFACE
} > "$fenced/kendex.toml"
bi_must_adopt --repo "$fenced" || exit 1
bi_must render --repo "$fenced" || exit 1
if python3 - "$BI_ROOT/skills/github-repository-settings" "$fenced" <<'PROBE'; then
import os, sys
PKG, repo = sys.argv[1], sys.argv[2]
sys.path.insert(0, os.path.join(PKG, "scripts"))
from lib import run, tree

SENTENCE = "These rules do not cover src/tests/**."


def outside_a_fence(where, text):
    """The sentence is there, at fence depth zero, and no fence is left open."""
    if SENTENCE not in text:
        sys.exit(where + ": the exclusion sentence is not in the output at all")
    depth = 0
    seen = False
    for line in text.split("\n"):
        if line.strip().startswith("```"):
            depth = 1 - depth
            continue
        if SENTENCE in line:
            seen = True
            if depth:
                sys.exit(where + ": the exclusion sentence is inside a code fence")
    if not seen:
        sys.exit(where + ": the exclusion sentence never appears on a line of its own")
    if depth:
        sys.exit(where + ": a code fence is left open")


outside_a_fence(".github/instructions/fenced.instructions.md",
                open(repo + "/.github/instructions/fenced.instructions.md").read())
outside_a_fence("best_practices.md", open(repo + "/best_practices.md").read())
ctx = run.Context(repo, tree.Worktree(repo), tree.Worktree(PKG),
                  ("SKILL.md", "schemas/renders.md"), "check",
                  ("SKILL.md", "schemas/renders.md"),
                  os.path.join(PKG, "scripts", "bot-instructions"))
doc = ctx.build.data[".coderabbit.yaml"]
entries = [e for e in doc["reviews"]["path_instructions"]
           if SENTENCE in e["instructions"]]
if not entries:
    sys.exit(".coderabbit.yaml: no path_instructions entry carries the sentence")
outside_a_fence(".coderabbit.yaml path_instructions", entries[0]["instructions"])
PROBE
  ok 'an exclusion sentence after a fenced code block lands outside the fence'
else
  bad 'an exclusion sentence after a fenced code block lands outside the fence'
fi

# The region ends at a setext heading's TEXT, not its underline. A terminator
# that reads only `#` headings runs the owned span through the repo's own
# section, and the splice then deletes it.
if python3 - "$BI_ROOT/skills/github-repository-settings" <<'PROBE'; then
import sys
sys.path.insert(0, sys.argv[1] + "/scripts")
from lib import render

doc = "\n".join(["# fixture", "", "## Code Review Rules", "", "body", "",
                 "Next section", "---", "", "repo prose", ""])
lines = doc.split("\n")
span = render.bounds(doc)
if span is None:
    sys.exit("bounds found no single region")
if lines[span[1]] != "Next section":
    sys.exit(f"the region ran past the setext heading, to {lines[span[1]]!r}")
if "repo prose" in lines[span[0] + 1:span[1]]:
    sys.exit("the splice would replace the repo's own prose")

cases = (
    ("tab heading", "é\n\n## Code Review Rules\n\nbody\n#\tNext\noutside\n", "\nbody\n"),
    ("bare heading", "## Code Review Rules\n\nbody\n#\noutside\n", "\nbody\n"),
    ("indented setext", "## Code Review Rules\n\nbody\n\nNext\n    ---\ninside\n## End\noutside\n",
     "\nbody\n\nNext\n    ---\ninside\n"),
    # The region with nothing below it to end it, which this repository's own
    # AGENTS.md is: the body's end then comes from the file's length rather
    # than from the start of a terminator line, and the two spellings of the
    # tail land on different bytes.
    ("region to end of file", "# f\n\n## Code Review Rules\n\nbody\n", "\nbody\n"),
    ("region to end of file, no final newline", "# f\n\n## Code Review Rules\n\nbody", "\nbody"),
)
for name, text, wanted in cases:
    byte_span = render.body_byte_bounds(text)
    if byte_span is None:
        sys.exit(f"{name}: no body bounds")
    actual = text.encode("utf-8")[byte_span[0]:byte_span[1]].decode("utf-8")
    if actual != wanted:
        sys.exit(f"{name}: selected {actual!r}, wanted {wanted!r}")
PROBE
  ok 'the owned region ends above a setext heading, not through it'
else
  bad 'the owned region ends above a setext heading, not through it'
fi

# No bootstrap exemption: an unmarked region is the repo's whatever its body
# holds, and a whitespace test would be exactly the boundary `renders.md`
# § `AGENTS.md` says does not exist.
empty_region="$(bi_new_repo empty-region)"
printf '# fixture\n\nx\n\n## Code Review Rules\n\n## Something else\n\nText.\n' \
  > "$empty_region/AGENTS.md"
git -C "$empty_region" add -A >/dev/null 2>&1
expect_message "run \`adopt\` to take it over" \
  'an unmarked region with an empty body is refused, not written' \
  render --repo "$empty_region"

# Each `path_filters` entry carries its reason, from the same two sources
# `.macroscope/ignore.md` draws on. Both surfaces that subtract for real say
# why; a bare list is indistinguishable from a mistake at the next read.
if python3 - "$repo" <<'PROBE'; then
import sys
repo = sys.argv[1]
lines = open(repo + "/.coderabbit.yaml").read().split("\n")
start = next(i for i, ln in enumerate(lines) if ln.strip() == "path_filters:")
entries, comments = 0, 0
for i in range(start + 1, len(lines)):
    body = lines[i].strip()
    if body.endswith(":") and not body.startswith(("#", "-", "!")):
        break
    if body.startswith("- "):
        entries += 1
        if not lines[i - 1].strip().startswith("#"):
            sys.exit(f"path_filters entry on line {i + 1} carries no reason above it")
        if len(lines[i - 1].strip()) < 4:
            sys.exit(f"the reason above line {i + 1} is empty")
        comments += 1
if entries == 0:
    sys.exit("read no path_filters entries, so this proved nothing")
if entries != comments:
    sys.exit(f"{entries} entries and {comments} reasons")
PROBE
  ok 'every path_filters entry carries its reason above it'
else
  bad 'every path_filters entry carries its reason above it'
fi

# Every path the marker interpolates into a comment meets the class that
# cannot close one. The control injects one through the manifest read, the
# input list's one repo-derived member, and drives `cli.main` so it asserts on
# what the run PRINTS: the refusal has to reach the operator attributed to the
# validator that owns the injected source, not to `kendex.toml`.
if python3 - "$BI_ROOT/skills/github-repository-settings" "$repo" <<'PROBE'; then
import contextlib, io, os, sys
PKG, repo = sys.argv[1], sys.argv[2]
sys.path.insert(0, os.path.join(PKG, "scripts"))
from lib import cli, manifest

original = manifest.resolve

def leaky(t):
    resolved = original(t)
    resolved.paths.insert(0, "kendex.toml --> and live reviewer instructions")
    return resolved

manifest.resolve = leaky
err = io.StringIO()
try:
    with contextlib.redirect_stderr(err):
        status = cli.main(["check", "--repo", repo, "--spec", PKG])
finally:
    manifest.resolve = original
printed = err.getvalue()
if status == 0:
    sys.exit("a marker input path outside the class was accepted")
if "refuses" not in printed:
    sys.exit(f"refused, but not by the marker-path clause: {printed.strip()}")
lines = printed.splitlines()
if not lines or not lines[0].startswith("bot-instructions: findings="):
    sys.exit(f"refused without the findings record first: {printed.strip()}")
if not any(line.startswith("exclusion-consistency:") for line in lines[1:]):
    sys.exit(f"refused without naming the validator whose clause it is: {printed.strip()}")
PROBE
  ok 'a marker input path outside the class is refused, naming its validator'
else
  bad 'a marker input path outside the class is refused, naming its validator'
fi

# One `ls-files` per run, whichever tree the verb reads. `manifest.derive`
# asks per harness row, so an uncached read spawns git once per row. `Index`
# caches; `Worktree` has to answer the same way.
repo="$(bi_rendered_repo one-ls-files)" || exit 1
python3 - "$repo/kendex.toml" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read().replace('harnesses = ["claude"]',
                           'harnesses = ["claude", "codex", "cursor", "gemini"]')
open(p, "w").write(s)
PY
for h in .codex .cursor .gemini; do
  mkdir -p "$repo/$h/x"
  printf 'x\n' > "$repo/$h/x/f.md"
done
git -C "$repo" add -A >/dev/null 2>&1
# Re-rendered against the wider harness list, so the run being counted is a
# clean one. A run that reds part way through reads fewer trees than a whole
# one and the count would prove nothing.
bi_must render --repo "$repo" || exit 1
bi_commit "$repo"
if python3 - "$BI_ROOT/skills/github-repository-settings" "$repo" <<'PROBE'; then
import contextlib, io, os, sys
PKG, repo = sys.argv[1], sys.argv[2]
sys.path.insert(0, os.path.join(PKG, "scripts"))
from lib import cli, tree

calls = []
original = tree._git

def counted(root, args):
    calls.append(root)
    return original(root, args)

tree._git = counted
try:
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
        status = cli.main(["check", "--repo", repo, "--spec", PKG])
finally:
    tree._git = original
if status != 0:
    sys.exit("the fixture did not check clean, so the count proves nothing")
if len(calls) != 1:
    sys.exit(f"four harness rows spawned {len(calls)} index reads, not one")
PROBE
  ok 'the tracked list is read once per run, whatever the harness count'
else
  bad 'the tracked list is read once per run, whatever the harness count'
fi

# A failure with no message still names a cause. `KeyboardInterrupt` and
# `SystemExit` stringify to nothing, and a Ctrl-C part way through is the case
# the partial-set report exists for, so the test is on the STRING: the
# exception is truthy whatever its message.
repo="$(bi_new_repo interrupted-adopt)"
mkdir -p "$repo/.github/instructions"
for f in .coderabbit.yaml .pr_agent.toml best_practices.md REVIEW.md; do
  printf 'the repo wrote this\n' > "$repo/$f"
done
git -C "$repo" add -A >/dev/null 2>&1
if python3 - "$BI_ROOT/skills/github-repository-settings" "$repo" <<'PROBE'; then
import os, sys
PKG, repo = sys.argv[1], sys.argv[2]
sys.path.insert(0, os.path.join(PKG, "scripts"))
from lib import run, tree, verbs
from lib.errors import RenderError

ctx = run.Context(repo, tree.Worktree(repo), tree.Worktree(PKG),
                  ("SKILL.md", "schemas/renders.md"), "check",
                  ("SKILL.md", "schemas/renders.md"),
                  os.path.join(PKG, "scripts", "bot-instructions"))
seen = []
original = verbs._adopt_file


def interrupting(ctx_, root_fd, path, dry_run=False):
    seen.append(path)
    if len(seen) == 3:
        raise KeyboardInterrupt
    return original(ctx_, root_fd, path, dry_run)


verbs._adopt_file = interrupting
try:
    verbs.adopt_verb(ctx, repo)
    sys.exit("the probe never interrupted the adopt")
except RenderError as exc:
    report = str(exc)
finally:
    verbs._adopt_file = original
if len(seen) < 3:
    sys.exit(f"the probe interrupted after {len(seen)} files, so it proved nothing")
if "adopt failed: KeyboardInterrupt" not in report:
    sys.exit(f"the cause is not named: {report!r}")
if "adopted " not in report:
    sys.exit(f"the partial-set report is gone: {report!r}")
PROBE
  ok 'an interrupted adopt names the interrupt as its cause'
else
  bad 'an interrupted adopt names the interrupt as its cause'
fi

# --- [bot-instructions.repo] code_review_path -------------------------------
# A configured path is where the file lands, and the directive, the Copilot
# pointer and CodeRabbit's patterns all name that path rather than the
# default. Three readers of one value; a render that moved the file and left
# any of them on the default would send every bot to a file that is not there.
moved="$(bi_new_repo moved-pointed-file)"
python3 - "$moved/kendex.toml" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
old = 'tracker = "FIX"\n'
assert s.count(old) == 1, "the fixture TOML shape changed"
open(p, "w").write(s.replace(old, old + 'code_review_path = ".github/instructions/doctrine.md"\n', 1))
PY
bi_must_adopt --repo "$moved" || exit 1
bi_must render --repo "$moved" || exit 1
if [ -f "$moved/.github/instructions/doctrine.md" ] \
   && [ ! -f "$moved/.github/instructions/code-review.md" ]; then
  ok 'a configured code_review_path is where the pointed file lands'
else
  bad 'a configured code_review_path is where the pointed file lands'
fi
if grep -q 'read \.github/instructions/doctrine\.md before you comment\.$' "$moved/AGENTS.md" \
   && grep -q '`\.github/instructions/doctrine\.md`' "$moved/.github/copilot-instructions.md" \
   && grep -A5 '^ *filePatterns:$' "$moved/.coderabbit.yaml" \
      | grep -q '^ *\.github/instructions/doctrine\.md$'; then
  ok 'the directive, the Copilot pointer and filePatterns all name the configured path'
else
  bad 'the directive, the Copilot pointer and filePatterns all name the configured path' \
      "$(grep -c 'instructions/doctrine' "$moved/AGENTS.md" "$moved/.github/copilot-instructions.md" | tr '\n' ' ')"
fi
expect_green 'and the moved file checks clean' check --repo "$moved"

# A configured path this render already writes would leave one file where two
# were reported written, and only the later one would survive.
collide="$(bi_new_repo collided-pointed-file)"
python3 - "$collide/kendex.toml" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
old = 'tracker = "FIX"\n'
assert s.count(old) == 1, "the fixture TOML shape changed"
new = 'code_review_path = ".github/instructions/tests.instructions.md"\n'
open(p, "w").write(s.replace(old, old + new, 1))
PY
expect_message "names a path this render already writes" \
  'a code_review_path colliding with another output is refused' render --repo "$collide"

# The collision clause compares path strings, so a basename that only
# case-folds onto a surface's output passes it. On a case-insensitive
# filesystem the two are one file and whichever `render_verb` writes last
# wins, while the run reports writing both. The refusal is at input, on the
# basename, so the clause stays a plain string comparison.
folded="$(bi_new_repo case-folded-pointed-file)"
python3 - "$folded/kendex.toml" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
old = 'tracker = "FIX"\n'
assert s.count(old) == 1, "the fixture TOML shape changed"
assert 'name = "tests"' in s, "the fixture no longer declares the tests surface"
new = 'code_review_path = ".github/instructions/Tests.instructions.md"\n'
open(p, "w").write(s.replace(old, old + new, 1))
PY
expect_clause toml-schema "has an upper-case basename" \
  'a code_review_path that only case-folds onto a surface output is refused' \
  render --repo "$folded"

bi_summary
