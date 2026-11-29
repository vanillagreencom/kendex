# `README.md`

Read when writing, editing or reviewing a `README.md`.

Write for the consumer's intended audience. Readers include people choosing or using the package and agents routed there by instructions. Include each section the package needs in this order.

1. A brief description: what it is and who it is for.
2. A screenshot, where the thing has a screen.
3. Features: one direct line each. Say what the person gets, never the command that does it.
4. Install: paste lines per route, no prose.
5. How it works: high level.
6. Sub-packages, where they exist: a table, one line each.
7. Setup or customise: only the must-know settings.
8. Licence.

Use plain words. Include technical terms and engineering details readers need to choose, install or use the package. Keep design rationale and implementation history in their owning documents. When `--help` provides the command listing, refer readers there. Read [the README example](../examples/readme.md).

When independent package parts need separate explanations under [the human-page split rule](human-page.md#when-to-split), keep How it works to one short paragraph and a pointer table. Each row names the person's question and links to its `documentation/HIW-<topic>.md` page. The end-to-end page owns the full explanation; the README introduces it without repeating its steps. Read [the finished HIW example](../examples/HIW-tasks.md) before writing a package page.
