# Docs Writing

Writing rules and finished examples for repository markdown and documentation HTML. Authors and reviewers use the same requirements for each kind of document.

## Features

- Supply a plain writing standard with examples.
- Offer a default repository layout for a repository with no established structure.
- Define the purpose and contents of each document type, and ship one finished example per type with a contrast drawn from a real failure.
- Keep in each file only what a reader of that file needs, with each file type's readers named in its section.
- Sort internal design claims into a decision record, an architecture doc, or the code, its tests and the tracker; sort help, procedures and reference contracts by document type.
- Guide a focused edit to existing text, and a rewrite that keeps only the rules a file's readers need, checked on their real tasks.
- Link decision-record work to the decider skill.

## Install

```bash
kendex add vanillagreencom/kendex --skill docs-writing
```

kendex also installs decider, which supplies the decision-record format, and the docs-writing-note hook on Claude Code, Codex and Pi.

## How it works

The author follows the [file-type guidance](SKILL.md#per-file-type) to find the rules and example for the document. The author verifies claims against their source. The [rewrite workflow](workflows/rewrite.md) uses the project's independent review route to check the result on readers' tasks.

On the first eligible Markdown edit of a session, the docs-writing-note hook uses the commit-guards `md-type` command to suggest the default type, rules and example. A project hook can use the global installation when its own scope has no `md-type`. When the hook has no file-type route, it points to the file-type table. The edit proceeds in either case. Where the project enables commit-guards, it checks changes at commit and can check a commit range in CI. Its md-type check rejects selected Markdown files with an unclosed fence or block. Its md-refs check verifies selected references. Refresh delivers the skill and the hook, so a repository needs no `AGENTS.md` line that sends Markdown edits here.

## Setup

Add repository writing instructions in `kendex.toml` under `[skill-instructions]`. kendex includes them in the installed skill.

## Licence

MIT, in the repository's LICENSE file.
