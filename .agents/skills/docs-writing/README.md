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

The author follows the file-type guidance in [SKILL.md](SKILL.md) to find the rules and example for the document. The author checks existing claims against the code. A focused change edits only the affected text. A rewrite names each file's readers, keeps a rule only where it prevents a real, costly mistake nothing else stops, and checks the result on readers' tasks through the independent review route in the [rewrite workflow](workflows/rewrite.md).

On the first Markdown edit of a session, the docs-writing-note hook suggests the default type, rules and example once where commit-guards is installed in the same scope. Without commit-guards, the hook sends the session to the route table in SKILL.md. It never blocks the edit. When the change is committed, and again over the range in CI, the commit-guards md-type check refuses a file that leaves a fence or block open, and md-refs checks references. Refresh delivers the skill and the hook, so a repository needs no `AGENTS.md` line that sends Markdown edits here.

## Setup

Add repository writing instructions in `kendex.toml` under `[skill-instructions]`. kendex includes them in the installed skill.

## Licence

MIT, in the repository's LICENSE file.
