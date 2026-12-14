---
name: bot-instructions
description: Released review-file owner fixture.
repo-effects:
  configured-by: bot-instructions
  summary: Renders the selected review files.
  writes:
    - ".github/copilot-instructions.md"
    - ".github/instructions/"
    - ".coderabbit.yaml"
    - ".pr_agent.toml"
    - "best_practices.md"
    - "REVIEW.md"
    - ".macroscope/"
    - "AGENTS.md"
  installer: "scripts/bot-instructions render"
  uninstaller: "scripts/bot-instructions retire"
  checker: "scripts/bot-instructions check"
  staged-checker: "scripts/bot-instructions check --staged"
  removal: Render the surviving review owner before removing this package.
---

# Review predecessor fixture

## Doctrine

### scope

Review the changed paths.

### rounds

Read the current head.

### render-out-of-scope

Review source inputs rather than their generated copies.

### reply-contract

Reply to each finding with its disposition.

## Default surfaces

```toml
[[surface]]
name = "docs-architecture"
globs = ["docs/architecture/**"]
reviewer_only = true
instructions = "Check that the documented boundaries match the code."
```
