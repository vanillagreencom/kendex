---
name: ux-copy
description: "Load when writing or reviewing any text a person sees in a product, including screens, command output, notifications, emails, and store pages."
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

# UX copy

Apply these rules to all new and changed text a person sees in a product, including refusals, notices, explainers, first-run text and terminal prompts. Include strings stored outside view files. Use `docs-writing` for documentation and `communication` for messages to the owner. A project's design system may set tone and terms within these rules.

## Required rules

- **Write for someone who does not know the product.** Ask whether they would understand the line. Use plain, concrete words that name the real thing. Cut vague metaphors and abstractions. On first run, “Start with a solid ground” → “Choose which apps to open at sign-in.”
- **Name the exact thing the user needs.** Give the name they need to find or use it. In a refusal when UxPlay is required, “AirPlay needs another program” → “Install UxPlay to receive AirPlay streams.”
- **Make each choice and control label clear on its own.** In the “When it shows” row, “Until a window opens” → “Stay visible until an app window opens.”
- **Use internal or technical terms only when the user acts on them.** Ordinary words used as internal metaphors, such as “ground,” “surface” and “its glass,” count too. “Its glass is on the glass page” → “Change the panel’s transparency in Appearance.”
- **Show text only when it helps the user.** Show a line only when the user can act on it or must know it. Keep only details that improve their decision or outcome, even when other details are true. Omit what someone who has used a computer already knows or what the title or control already says. Made-up explainer “Dropdown menus: dropdown menus are menus that expand a list when clicked.” → Omit the line.
- **Use everyday phrasing people expect.** For relative times, “this minute” → “just now”.
- **Use one short sentence when it is clear.** Use a longer line when it makes the meaning clear. In a notice, “Try again later” → “Wait until the upload finishes, then try again.”
- **Give higher-stakes choices more care.** Write and check critical, security, risky, irreversible and destructive choices more closely than ordinary text. Use the length needed to state the exact effect. In a terminal prompt, “Delete this backup? [y/N]” → “Permanently delete the June 12 backup from this drive? You won’t be able to restore files from it. [y/N]”

## Confirmation and empty states

- Put values, affected items and consequences the user needs to check in the confirmation body when the title and controls leave them open. If replacing a transcript deletes the old one, “Click Replace to replace this transcript.” → “Your current transcript will be deleted.”
- Explain an empty area when its meaning is unclear. Give an action when it helps. “Nothing here” → “No transcripts yet. Record a meeting to create one.”

## Existing text

A repository may choose a separate, one-time pass over its existing user-facing text. Installation triggers no pass.

## Pull requests

For each visible string the change adds or changes, list its exact before and after text in the pull request body. Identify where it appears and mark the before value as absent for a new string. Apply the rules to each after value before submitting.
