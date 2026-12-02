# D001: Portable install record

[← Decision Index](INDEX.md)

**Date**: 2026-09-19

**Status**: Active

**Research**: [KEN-1584](https://linear.app/vanillagreen/issue/KEN-1584/kendex-lockjson-becomes-a-committed-portable-file)

**Decision**: Commit `.kendex-lock.json` with the renders it records so every clone recognizes them as managed. Record each position relative to the root and record a path source as declared. Leave the checkout root itself out. Keep the install's delivery, time and checkout root in the machine-local `.cache/kendex/lock-local.json`, which Git ignores. A field belongs in the committed record when its value is the same in every clone at the same commit.

**Why**: A lock written per machine left every fresh clone, second machine and linked worktree with renders and no record, so every package read as files kendex never wrote and a stale install ran for days under a clean drift notice.

**Rejected**: Keeping the lock per machine and settling every clone with `--record-existing`: the settle needs consent on every clone and reports nothing about staleness. Recording a path source by the directory it resolved to: an absolute path names the writing machine, and every other clone reads its installs as rebound.

**Revisit when**: A person respelling a path declaration is common enough that the rebind refusal needs a remedy of its own.
