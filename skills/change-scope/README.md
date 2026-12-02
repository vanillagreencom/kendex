# change-scope

The shared change classifier for kendex-managed repositories. It names a change's class once, and the CI checks, the review depth and the work tier orch picks all read that one answer.

## Features

- Classifies a pull-request or merge-group range as `render`, `trivial`, `micro`, `small` or `standard`.
- Classifies a work item before its branch exists, from its size estimate, the classes it holds and the paths it names.
- Reads repository policy from the base commit, not from the change.
- Counts a branch's production, test and generated lines the same way for every caller.
- Checks that each changed generated install file matches a fresh generation of it.
- Offers `trivial` at any size for qualifying changes confined to kendex manifests, JSON settings files and ordinary Markdown.
- Keeps a removed test at `small` or wider.
- Treats anything it cannot prove as `standard`, and says whether it measured the change.

## Install

```sh
kendex add vanillagreencom/kendex --skill change-scope
```

## How it works

The classifier reads the range's changed paths, the settings the base commit holds and the shared path rules. A change to generated files is `render` only when generating them again gives the same files. Rule documents such as decision records and architecture documents take `standard`, which requires full review. See [Classes](SKILL.md#classes) for the exceptions to `trivial` and `change-scope --help` for the supported overrides. Other qualifying few-line or one-folder changes get their class by size. A file that gates a merge, runs as a hook or registers a coding tool's hooks, permissions or MCP servers keeps full checks, and so does a change to the catalogs a manifest installs from. Other packages turn the class into their own decision.

The contracts and settings are in [SKILL.md](SKILL.md), `change-scope --help` and `harness-only --help`.

## Licence

MIT, in the repository's LICENSE file.
