---
name: ui-copy
description: "Load when writing or reviewing text a person sees in a product, including strings stored outside view files."
license: MIT
user-invocable: true
metadata:
  author: "vanillagreen"
  source: "kendex"
  repository: "https://github.com/vanillagreencom/kendex"
  bugs: "https://github.com/vanillagreencom/kendex/issues"
---

<!-- kendex:project-instructions:start -->
## Project Instructions

<!-- kendex:shared-instructions:start -->
Problems with a kendex-owned skill go through `kendex report`; check ownership in the file first.
<!-- kendex:shared-instructions:end -->
<!-- kendex:project-instructions:end -->

# UI copy

Apply these rules to product text. Use `docs-writing` for documentation and `communication` for messages to the owner. A project's design system may set tone and terms within these rules.

## Required rules

- **Use technical or internal terms only when the user acts on them.** In a confirmation, replace “Engine: Parakeet” with “Replace this transcript?” when the decision is whether to replace it.
- **Show a message only when the user can act on it or must know it.** When the transcript remains available and the user has nothing to do, omit the background message “The transcript used Meet tab audio, which memsira doesn't save, so Re-transcribe keeps the tab's text there”.
- **Use everyday phrasing people expect.** For relative times, replace “this minute” with “just now”. Use familiar labels such as “2 min ago” and “Yesterday” as time passes.
- **Use one short sentence when it conveys what the user needs.** Replace “The transcript came from Meet. Re-transcribing will keep it as it is.” with “Re-transcribing will keep your transcript as it is.”
- **Leave out text that repeats a title or control.** Below the title “Replace this transcript?” and beside a “Replace” button, replace “Click Replace to replace this transcript.” with “Your current transcript will be deleted.” when that consequence applies.

## Confirmation and empty states

- In a confirmation, use the body for material values, affected items or consequences that users need to check before accepting and that the title and controls leave open.
- When a blank area would leave users unsure what it means, show a plain line that explains the state. Add an action when it helps the user move forward.

## Pull requests

For each visible string the change adds or changes, list its exact before and after text in the pull request body. Identify where it appears and mark the before value as absent for a new string. Apply the rules to each after value before submitting.
